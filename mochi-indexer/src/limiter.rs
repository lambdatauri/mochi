//! Source-aware bound on background work that reads originals: hash streams
//! and preview generation share one budget and the per-volume limits
//! (implementation plan §3.2, §5.1, ADR 0028).

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mochi_core::StorageMedium;

/// How often a blocked caller rechecks cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// What a permit is for. Both kinds share the global budget and count
/// toward the volume they read.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Work {
    Hash,
    Preview,
}

impl Work {
    const fn index(self) -> usize {
        match self {
            Self::Hash => 0,
            Self::Preview => 1,
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Hash => Self::Preview,
            Self::Preview => Self::Hash,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkLimits {
    pub global: usize,
    /// Preview workers at most, also bounded by `global`; each is a LibRaw
    /// process with its own memory.
    pub previews: usize,
    /// Streams on a rotational volume, or one whose medium is unknown.
    pub per_volume: usize,
    /// Streams on a solid-state volume.
    pub per_solid_state_volume: usize,
}

impl Default for WorkLimits {
    /// Sized for this computer; see [`WorkLimits::automatic`].
    fn default() -> Self {
        Self::automatic(host_parallelism())
    }
}

/// Logical CPUs available to the process, or one if the platform cannot say.
#[must_use]
pub fn host_parallelism() -> usize {
    std::thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

impl WorkLimits {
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
            previews: streams,
            per_volume: 1,
            per_solid_state_volume: streams,
        }
    }

    /// The same limits with at most `previews` preview workers.
    #[must_use]
    pub const fn with_previews(self, previews: usize) -> Self {
        Self { previews, ..self }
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
            previews: at_least_one(self.previews),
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
    limits: WorkLimits,
    /// While AI analysis runs on the CPU, background work shrinks to
    /// [`WorkLimits::MIN_STREAMS`] so the two do not starve each other.
    reduced: bool,
    total: usize,
    per_volume: HashMap<u64, usize>,
    /// Permits held, by [`Work::index`].
    held: [usize; 2],
    /// Callers blocked in [`WorkLimiter::acquire`], by [`Work::index`].
    waiting: [usize; 2],
}

impl Active {
    fn capacity(&self) -> usize {
        if self.reduced {
            self.limits.global.min(WorkLimits::MIN_STREAMS)
        } else {
            self.limits.global
        }
    }
}

/// Grants permits to hash; a permit is released when dropped.
#[derive(Debug)]
pub struct WorkLimiter {
    active: Mutex<Active>,
    released: Condvar,
}

impl WorkLimiter {
    /// Limits below one are raised to one so progress is always possible.
    #[must_use]
    pub fn new(limits: WorkLimits) -> Self {
        Self {
            active: Mutex::new(Active {
                limits: limits.normalized(),
                reduced: false,
                total: 0,
                per_volume: HashMap::new(),
                held: [0; 2],
                waiting: [0; 2],
            }),
            released: Condvar::new(),
        }
    }

    #[must_use]
    pub fn limits(&self) -> WorkLimits {
        self.lock().limits
    }

    /// Apply new limits without a restart. Raising them wakes blocked
    /// callers; lowering them lets streams already running finish.
    pub fn set_limits(&self, limits: WorkLimits) {
        self.lock().limits = limits.normalized();
        self.released.notify_all();
    }

    /// Shrink the budget while AI analysis runs on the CPU, or restore it.
    /// Work already running finishes.
    pub fn set_reduced(&self, reduced: bool) {
        self.lock().reduced = reduced;
        self.released.notify_all();
    }

    pub fn try_acquire(
        &self,
        work: Work,
        volume: u64,
        medium: StorageMedium,
    ) -> Option<WorkPermit<'_>> {
        let mut active = self.lock();
        self.grant(&mut active, work, volume, medium)
    }

    /// Block until a permit for `volume` is free. Returns `None` once `cancel`
    /// is set.
    pub fn acquire(
        &self,
        work: Work,
        volume: u64,
        medium: StorageMedium,
        cancel: &AtomicBool,
    ) -> Option<WorkPermit<'_>> {
        let mut active = self.lock();
        active.waiting[work.index()] += 1;
        let permit = loop {
            if cancel.load(Ordering::Relaxed) {
                break None;
            }
            if let Some(permit) = self.grant(&mut active, work, volume, medium) {
                break Some(permit);
            }
            active = self
                .released
                .wait_timeout(active, CANCEL_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        active.waiting[work.index()] -= 1;
        permit
    }

    fn grant(
        &self,
        active: &mut Active,
        work: Work,
        volume: u64,
        medium: StorageMedium,
    ) -> Option<WorkPermit<'_>> {
        let capacity = active.capacity();
        let on_volume = active.per_volume.get(&volume).copied().unwrap_or(0);
        if active.total >= capacity || on_volume >= active.limits.for_medium(medium) {
            return None;
        }
        if work == Work::Preview && active.held[work.index()] >= active.limits.previews {
            return None;
        }
        // While the other kind is waiting with nothing running, keep the
        // last slot for it, so hashing never starves previews or the
        // reverse. A budget of one slot is shared in turn instead.
        let other = work.other().index();
        if capacity > 1
            && active.held[other] == 0
            && active.waiting[other] > 0
            && active.total + 1 >= capacity
        {
            return None;
        }
        active.total += 1;
        active.held[work.index()] += 1;
        *active.per_volume.entry(volume).or_default() += 1;
        Some(WorkPermit {
            limiter: self,
            work,
            volume,
        })
    }

    /// Counters stay consistent even if a permit holder panicked.
    fn lock(&self) -> MutexGuard<'_, Active> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub struct WorkPermit<'a> {
    limiter: &'a WorkLimiter,
    work: Work,
    volume: u64,
}

impl Drop for WorkPermit<'_> {
    fn drop(&mut self) {
        let mut active = self.limiter.lock();
        active.total -= 1;
        active.held[self.work.index()] -= 1;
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

    use super::Work::{Hash, Preview};
    use super::{WorkLimiter, WorkLimits};

    const LIMITS: WorkLimits = WorkLimits {
        global: 3,
        previews: 3,
        per_volume: 1,
        per_solid_state_volume: 2,
    };

    #[test]
    fn enforces_global_and_per_volume_limits() {
        let limiter = WorkLimiter::new(WorkLimits {
            global: 2,
            previews: 2,
            ..LIMITS
        });
        let first = limiter.try_acquire(Hash, 1, Rotational).unwrap();
        assert!(
            limiter.try_acquire(Hash, 1, Rotational).is_none(),
            "one stream per volume"
        );
        let second = limiter.try_acquire(Hash, 2, Rotational).unwrap();
        assert!(
            limiter.try_acquire(Hash, 3, Rotational).is_none(),
            "two streams globally"
        );
        drop(first);
        let third = limiter.try_acquire(Hash, 1, Rotational).unwrap();
        drop((second, third));
        assert!(limiter.try_acquire(Hash, 3, Rotational).is_some());
    }

    #[test]
    fn solid_state_volumes_allow_more_streams() {
        let limiter = WorkLimiter::new(LIMITS);
        let first = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        let second = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_none());
        let rotational = limiter.try_acquire(Hash, 2, Rotational).unwrap();
        assert!(
            limiter.try_acquire(Hash, 3, SolidState).is_none(),
            "the global limit still applies"
        );
        drop((first, second, rotational));
    }

    #[test]
    fn unknown_media_are_read_like_spinning_disks() {
        let limiter = WorkLimiter::new(LIMITS);
        let _held = limiter.try_acquire(Hash, 1, Unknown).unwrap();
        assert!(limiter.try_acquire(Hash, 1, Unknown).is_none());
        assert_eq!(LIMITS.for_medium(StorageMedium::default()), 1);
    }

    #[test]
    fn zero_limits_still_allow_progress() {
        let limiter = WorkLimiter::new(WorkLimits {
            global: 0,
            previews: 0,
            per_volume: 0,
            per_solid_state_volume: 0,
        });
        assert_eq!(
            limiter.limits(),
            WorkLimits {
                global: 1,
                previews: 1,
                per_volume: 1,
                per_solid_state_volume: 1,
            }
        );
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_some());
    }

    #[test]
    fn concurrent_holders_never_exceed_limits() {
        let limiter = WorkLimiter::new(WorkLimits {
            global: 3,
            previews: 3,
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
                        let _permit = limiter.acquire(Hash, volume, Rotational, cancel).unwrap();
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
        assert_eq!(WorkLimits::automatic(1).global, 2);
        assert_eq!(WorkLimits::automatic(4).global, 2);
        assert_eq!(WorkLimits::automatic(7).global, 4);
        let limits = WorkLimits::automatic(16);
        assert_eq!(limits, WorkLimits::with_streams(8));
        assert_eq!(limits.per_solid_state_volume, 8);
        assert_eq!(limits.per_volume, 1, "spinning disks stay sequential");
        assert_eq!(WorkLimits::max_streams(1), 2);
        assert_eq!(WorkLimits::max_streams(16), 16);
    }

    #[test]
    fn raising_limits_wakes_blocked_callers() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(1));
        let _held = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| limiter.acquire(Hash, 1, SolidState, &cancel).is_some());
            thread::sleep(Duration::from_millis(20));
            limiter.set_limits(WorkLimits::with_streams(2));
            assert!(waiter.join().unwrap());
        });
    }

    #[test]
    fn lowering_limits_lets_running_streams_finish() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(3));
        let first = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        let second = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        limiter.set_limits(WorkLimits::with_streams(1));
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_none());
        drop(first);
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_none());
        drop(second);
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_some());
    }

    #[test]
    fn blocked_acquire_returns_when_cancelled() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(4));
        let _held = limiter.try_acquire(Hash, 1, Rotational).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| limiter.acquire(Hash, 1, Rotational, &cancel).is_none());
            thread::sleep(Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
            assert!(waiter.join().unwrap());
        });
    }

    #[test]
    fn hashing_and_previews_share_the_budget_and_volume_limits() {
        let limiter = WorkLimiter::new(LIMITS);
        let hash = limiter.try_acquire(Hash, 1, Rotational).unwrap();
        // A spinning disk serves one reader, whatever it reads for.
        assert!(limiter.try_acquire(Preview, 1, Rotational).is_none());
        let preview = limiter.try_acquire(Preview, 2, SolidState).unwrap();
        let another = limiter.try_acquire(Preview, 2, SolidState).unwrap();
        assert!(
            limiter.try_acquire(Hash, 3, SolidState).is_none(),
            "global limit"
        );
        drop((hash, preview, another));
    }

    #[test]
    fn previews_have_their_own_cap() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(4).with_previews(1));
        let _preview = limiter.try_acquire(Preview, 1, SolidState).unwrap();
        assert!(limiter.try_acquire(Preview, 1, SolidState).is_none());
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_some());
    }

    #[test]
    fn a_waiting_kind_keeps_the_last_slot() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(3));
        let cancel = AtomicBool::new(false);
        let first = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        let second = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        // The spinning disk the preview needs is busy, so it keeps waiting.
        let busy_disk = limiter.try_acquire(Hash, 2, Rotational).unwrap();
        thread::scope(|scope| {
            let preview =
                scope.spawn(|| limiter.acquire(Preview, 2, Rotational, &cancel).is_some());
            thread::sleep(Duration::from_millis(150));
            drop(first);
            // One slot is free, but it is kept for the waiting preview.
            assert!(limiter.try_acquire(Hash, 1, SolidState).is_none());
            drop(busy_disk);
            assert!(preview.join().unwrap());
        });
        drop(second);
    }

    #[test]
    fn a_single_slot_is_shared_in_turn() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(1));
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let hashing = scope.spawn(|| {
                for _ in 0..20 {
                    drop(limiter.acquire(Hash, 1, SolidState, &cancel).unwrap());
                }
            });
            let previews = scope.spawn(|| {
                for _ in 0..20 {
                    drop(limiter.acquire(Preview, 1, SolidState, &cancel).unwrap());
                }
            });
            hashing.join().unwrap();
            previews.join().unwrap();
        });
    }

    #[test]
    fn cpu_analysis_shrinks_the_budget_until_it_ends() {
        let limiter = WorkLimiter::new(WorkLimits::with_streams(8));
        limiter.set_reduced(true);
        let first = limiter.try_acquire(Hash, 1, SolidState).unwrap();
        let second = limiter.try_acquire(Preview, 1, SolidState).unwrap();
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_none());
        limiter.set_reduced(false);
        assert!(limiter.try_acquire(Hash, 1, SolidState).is_some());
        drop((first, second));
    }
}
