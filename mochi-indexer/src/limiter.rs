//! Source-aware bound on simultaneous hash streams (implementation plan §3.2).

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mochi_core::StorageMedium;

/// How often a blocked caller rechecks cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HashLimits {
    pub global: usize,
    /// Streams on a rotational volume, or one whose medium is unknown.
    pub per_volume: usize,
    /// Streams on a solid-state volume.
    pub per_solid_state_volume: usize,
}

impl Default for HashLimits {
    /// Sized for this computer; see [`HashLimits::automatic`].
    fn default() -> Self {
        Self::automatic(host_parallelism())
    }
}

/// Logical CPUs available to the process, or one if the platform cannot say.
#[must_use]
pub fn host_parallelism() -> usize {
    std::thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

impl HashLimits {
    /// The fewest streams Mochi uses, so reading one file overlaps another
    /// even on a single-core machine.
    pub const MIN_STREAMS: usize = 2;

    /// `streams` in total and on one solid-state volume. Spinning and unknown
    /// disks are still read one file at a time so they never seek between
    /// streams; solid-state disks need several reads in flight to approach
    /// their bandwidth, especially behind a USB bridge.
    #[must_use]
    pub const fn with_streams(streams: usize) -> Self {
        Self {
            global: streams,
            per_volume: 1,
            per_solid_state_volume: streams,
        }
    }

    /// One stream per two logical CPUs, rounded up. Each stream hashes on at
    /// most one core while its reads overlap, so hashing alone keeps about
    /// half the machine busy and leaves the rest responsive.
    #[must_use]
    pub const fn automatic(parallelism: usize) -> Self {
        let streams = parallelism.div_ceil(2);
        Self::with_streams(if streams < Self::MIN_STREAMS {
            Self::MIN_STREAMS
        } else {
            streams
        })
    }

    /// The most streams a user may configure: one per logical CPU.
    #[must_use]
    pub const fn max_streams(parallelism: usize) -> usize {
        if parallelism < Self::MIN_STREAMS {
            Self::MIN_STREAMS
        } else {
            parallelism
        }
    }

    /// Limits below one are raised to one so progress is always possible.
    const fn normalized(self) -> Self {
        const fn at_least_one(value: usize) -> usize {
            if value == 0 { 1 } else { value }
        }
        Self {
            global: at_least_one(self.global),
            per_volume: at_least_one(self.per_volume),
            per_solid_state_volume: at_least_one(self.per_solid_state_volume),
        }
    }

    #[must_use]
    pub const fn for_medium(&self, medium: StorageMedium) -> usize {
        match medium {
            StorageMedium::SolidState => self.per_solid_state_volume,
            StorageMedium::Rotational | StorageMedium::Unknown => self.per_volume,
        }
    }
}

#[derive(Debug)]
struct Active {
    limits: HashLimits,
    total: usize,
    per_volume: HashMap<u64, usize>,
}

/// Grants permits to hash; a permit is released when dropped.
#[derive(Debug)]
pub struct HashLimiter {
    active: Mutex<Active>,
    released: Condvar,
}

impl HashLimiter {
    /// Limits below one are raised to one so progress is always possible.
    #[must_use]
    pub fn new(limits: HashLimits) -> Self {
        Self {
            active: Mutex::new(Active {
                limits: limits.normalized(),
                total: 0,
                per_volume: HashMap::new(),
            }),
            released: Condvar::new(),
        }
    }

    #[must_use]
    pub fn limits(&self) -> HashLimits {
        self.lock().limits
    }

    /// Apply new limits without a restart. Raising them wakes blocked
    /// callers; lowering them lets streams already running finish.
    pub fn set_limits(&self, limits: HashLimits) {
        self.lock().limits = limits.normalized();
        self.released.notify_all();
    }

    pub fn try_acquire(&self, volume: u64, medium: StorageMedium) -> Option<HashPermit<'_>> {
        let mut active = self.lock();
        self.grant(&mut active, volume, medium)
    }

    /// Block until a permit for `volume` is free. Returns `None` once `cancel`
    /// is set.
    pub fn acquire(
        &self,
        volume: u64,
        medium: StorageMedium,
        cancel: &AtomicBool,
    ) -> Option<HashPermit<'_>> {
        let mut active = self.lock();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(permit) = self.grant(&mut active, volume, medium) {
                return Some(permit);
            }
            active = self
                .released
                .wait_timeout(active, CANCEL_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn grant(
        &self,
        active: &mut Active,
        volume: u64,
        medium: StorageMedium,
    ) -> Option<HashPermit<'_>> {
        let on_volume = active.per_volume.get(&volume).copied().unwrap_or(0);
        if active.total >= active.limits.global || on_volume >= active.limits.for_medium(medium) {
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

    use mochi_core::StorageMedium::{self, Rotational, SolidState, Unknown};

    use super::{HashLimiter, HashLimits};

    const LIMITS: HashLimits = HashLimits {
        global: 3,
        per_volume: 1,
        per_solid_state_volume: 2,
    };

    #[test]
    fn enforces_global_and_per_volume_limits() {
        let limiter = HashLimiter::new(HashLimits {
            global: 2,
            ..LIMITS
        });
        let first = limiter.try_acquire(1, Rotational).unwrap();
        assert!(
            limiter.try_acquire(1, Rotational).is_none(),
            "one stream per volume"
        );
        let second = limiter.try_acquire(2, Rotational).unwrap();
        assert!(
            limiter.try_acquire(3, Rotational).is_none(),
            "two streams globally"
        );
        drop(first);
        let third = limiter.try_acquire(1, Rotational).unwrap();
        drop((second, third));
        assert!(limiter.try_acquire(3, Rotational).is_some());
    }

    #[test]
    fn solid_state_volumes_allow_more_streams() {
        let limiter = HashLimiter::new(LIMITS);
        let first = limiter.try_acquire(1, SolidState).unwrap();
        let second = limiter.try_acquire(1, SolidState).unwrap();
        assert!(limiter.try_acquire(1, SolidState).is_none());
        let rotational = limiter.try_acquire(2, Rotational).unwrap();
        assert!(
            limiter.try_acquire(3, SolidState).is_none(),
            "the global limit still applies"
        );
        drop((first, second, rotational));
    }

    #[test]
    fn unknown_media_are_read_like_spinning_disks() {
        let limiter = HashLimiter::new(LIMITS);
        let _held = limiter.try_acquire(1, Unknown).unwrap();
        assert!(limiter.try_acquire(1, Unknown).is_none());
        assert_eq!(LIMITS.for_medium(StorageMedium::default()), 1);
    }

    #[test]
    fn zero_limits_still_allow_progress() {
        let limiter = HashLimiter::new(HashLimits {
            global: 0,
            per_volume: 0,
            per_solid_state_volume: 0,
        });
        assert_eq!(
            limiter.limits(),
            HashLimits {
                global: 1,
                per_volume: 1,
                per_solid_state_volume: 1,
            }
        );
        assert!(limiter.try_acquire(1, SolidState).is_some());
    }

    #[test]
    fn concurrent_holders_never_exceed_limits() {
        let limiter = HashLimiter::new(HashLimits {
            global: 3,
            per_volume: 2,
            per_solid_state_volume: 2,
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
                        let _permit = limiter.acquire(volume, Rotational, cancel).unwrap();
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
    fn automatic_limits_use_half_the_logical_cpus() {
        assert_eq!(HashLimits::automatic(1).global, 2);
        assert_eq!(HashLimits::automatic(4).global, 2);
        assert_eq!(HashLimits::automatic(7).global, 4);
        let limits = HashLimits::automatic(16);
        assert_eq!(limits, HashLimits::with_streams(8));
        assert_eq!(limits.per_solid_state_volume, 8);
        assert_eq!(limits.per_volume, 1, "spinning disks stay sequential");
        assert_eq!(HashLimits::max_streams(1), 2);
        assert_eq!(HashLimits::max_streams(16), 16);
    }

    #[test]
    fn raising_limits_wakes_blocked_callers() {
        let limiter = HashLimiter::new(HashLimits::with_streams(1));
        let _held = limiter.try_acquire(1, SolidState).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| limiter.acquire(1, SolidState, &cancel).is_some());
            thread::sleep(Duration::from_millis(20));
            limiter.set_limits(HashLimits::with_streams(2));
            assert!(waiter.join().unwrap());
        });
    }

    #[test]
    fn lowering_limits_lets_running_streams_finish() {
        let limiter = HashLimiter::new(HashLimits::with_streams(3));
        let first = limiter.try_acquire(1, SolidState).unwrap();
        let second = limiter.try_acquire(1, SolidState).unwrap();
        limiter.set_limits(HashLimits::with_streams(1));
        assert!(limiter.try_acquire(1, SolidState).is_none());
        drop(first);
        assert!(limiter.try_acquire(1, SolidState).is_none());
        drop(second);
        assert!(limiter.try_acquire(1, SolidState).is_some());
    }

    #[test]
    fn blocked_acquire_returns_when_cancelled() {
        let limiter = HashLimiter::new(HashLimits::with_streams(4));
        let _held = limiter.try_acquire(1, Rotational).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| limiter.acquire(1, Rotational, &cancel).is_none());
            thread::sleep(Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
            assert!(waiter.join().unwrap());
        });
    }
}
