//! Source-aware bound on simultaneous hash streams (implementation plan §3.2).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often a blocked caller rechecks cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HashLimits {
    pub global: usize,
    pub per_volume: usize,
}

impl Default for HashLimits {
    /// Two streams in total and one per physical volume, so spinning disks
    /// are read sequentially.
    fn default() -> Self {
        Self {
            global: 2,
            per_volume: 1,
        }
    }
}

#[derive(Debug, Default)]
struct Active {
    total: usize,
    per_volume: HashMap<u64, usize>,
}

/// Grants permits to hash; a permit is released when dropped.
#[derive(Debug)]
pub struct HashLimiter {
    limits: HashLimits,
    active: Mutex<Active>,
    released: Condvar,
}

impl HashLimiter {
    /// Limits below one are raised to one so progress is always possible.
    #[must_use]
    pub fn new(limits: HashLimits) -> Self {
        Self {
            limits: HashLimits {
                global: limits.global.max(1),
                per_volume: limits.per_volume.max(1),
            },
            active: Mutex::new(Active::default()),
            released: Condvar::new(),
        }
    }

    #[must_use]
    pub fn limits(&self) -> HashLimits {
        self.limits
    }

    pub fn try_acquire(&self, volume: u64) -> Option<HashPermit<'_>> {
        let mut active = self.lock();
        self.grant(&mut active, volume)
    }

    /// Block until a permit for `volume` is free. Returns `None` once `cancel`
    /// is set.
    pub fn acquire(&self, volume: u64, cancel: &AtomicBool) -> Option<HashPermit<'_>> {
        let mut active = self.lock();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(permit) = self.grant(&mut active, volume) {
                return Some(permit);
            }
            active = self
                .released
                .wait_timeout(active, CANCEL_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn grant(&self, active: &mut Active, volume: u64) -> Option<HashPermit<'_>> {
        let on_volume = active.per_volume.get(&volume).copied().unwrap_or(0);
        if active.total >= self.limits.global || on_volume >= self.limits.per_volume {
            return None;
        }
        active.total += 1;
        *active.per_volume.entry(volume).or_default() += 1;
        Some(HashPermit {
            limiter: self,
            volume,
        })
    }

    /// Counters stay consistent even if a permit holder panicked.
    fn lock(&self) -> MutexGuard<'_, Active> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub struct HashPermit<'a> {
    limiter: &'a HashLimiter,
    volume: u64,
}

impl Drop for HashPermit<'_> {
    fn drop(&mut self) {
        let mut active = self.limiter.lock();
        active.total -= 1;
        if let Some(count) = active.per_volume.get_mut(&self.volume) {
            *count -= 1;
            if *count == 0 {
                active.per_volume.remove(&self.volume);
            }
        }
        drop(active);
        self.limiter.released.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    use super::{HashLimiter, HashLimits};

    #[test]
    fn enforces_global_and_per_volume_limits() {
        let limiter = HashLimiter::new(HashLimits::default());
        let first = limiter.try_acquire(1).unwrap();
        assert!(limiter.try_acquire(1).is_none(), "one stream per volume");
        let second = limiter.try_acquire(2).unwrap();
        assert!(limiter.try_acquire(3).is_none(), "two streams globally");
        drop(first);
        let third = limiter.try_acquire(1).unwrap();
        drop((second, third));
        assert!(limiter.try_acquire(3).is_some());
    }

    #[test]
    fn zero_limits_still_allow_progress() {
        let limiter = HashLimiter::new(HashLimits {
            global: 0,
            per_volume: 0,
        });
        assert_eq!(
            limiter.limits(),
            HashLimits {
                global: 1,
                per_volume: 1
            }
        );
        assert!(limiter.try_acquire(1).is_some());
    }

    #[test]
    fn concurrent_holders_never_exceed_limits() {
        let limiter = HashLimiter::new(HashLimits {
            global: 3,
            per_volume: 2,
        });
        let active = AtomicUsize::new(0);
        let on_volume_zero = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let peak_volume_zero = AtomicUsize::new(0);
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            for worker in 0..12_u64 {
                let (limiter, active, on_volume_zero, peak, peak_volume_zero, cancel) = (
                    &limiter,
                    &active,
                    &on_volume_zero,
                    &peak,
                    &peak_volume_zero,
                    &cancel,
                );
                scope.spawn(move || {
                    let volume = worker % 3;
                    for _ in 0..5 {
                        let _permit = limiter.acquire(volume, cancel).unwrap();
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        if volume == 0 {
                            let now = on_volume_zero.fetch_add(1, Ordering::SeqCst) + 1;
                            peak_volume_zero.fetch_max(now, Ordering::SeqCst);
                        }
                        thread::sleep(Duration::from_millis(1));
                        if volume == 0 {
                            on_volume_zero.fetch_sub(1, Ordering::SeqCst);
                        }
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert!(peak.load(Ordering::SeqCst) <= 3);
        assert!(peak_volume_zero.load(Ordering::SeqCst) <= 2);
    }

    #[test]
    fn blocked_acquire_returns_when_cancelled() {
        let limiter = HashLimiter::new(HashLimits::default());
        let _held = limiter.try_acquire(1).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| limiter.acquire(1, &cancel).is_none());
            thread::sleep(Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
            assert!(waiter.join().unwrap());
        });
    }
}
