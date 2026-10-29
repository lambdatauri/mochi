//! Recent hashing speed per source, for progress estimates.
//!
//! Workers report bytes as they read them and each file they finish. Totals
//! are kept per source and second for a short window, so recording costs one
//! short lock and the window's size never depends on how fast files arrive.
//! Sources on different disks hash at their own speeds, so each has its own.
//! Nothing is persisted: the speed is a projection of work in progress.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use uuid::Uuid;

/// How far back the speed looks.
const WINDOW: Duration = Duration::from_secs(30);
/// Less activity than this gives too noisy a speed to show.
const MIN_SPAN: Duration = Duration::from_secs(10);
/// With nothing read for this long, hashing has stopped or is paused.
const IDLE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Throughput {
    pub bytes_per_second: f64,
    pub files_per_second: f64,
}

#[derive(Debug)]
pub struct HashThroughput {
    origin: Instant,
    sources: Mutex<HashMap<Uuid, VecDeque<Second>>>,
}

#[derive(Clone, Copy, Debug)]
struct Second {
    index: u64,
    bytes: u64,
    files: u64,
}

impl Default for HashThroughput {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl HashThroughput {
    #[must_use]
    pub fn new(origin: Instant) -> Self {
        Self {
            origin,
            sources: Mutex::new(HashMap::new()),
        }
    }

    pub fn record_bytes(&self, source: Uuid, now: Instant, bytes: u64) {
        self.record(source, now, bytes, 0);
    }

    pub fn record_file(&self, source: Uuid, now: Instant) {
        self.record(source, now, 0, 1);
    }

    fn record(&self, source: Uuid, now: Instant, bytes: u64, files: u64) {
        let index = self.second(now);
        let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        let seconds = sources.entry(source).or_default();
        match seconds.back_mut() {
            // Workers race to record; a late sample joins the latest second.
            Some(last) if last.index >= index => {
                last.bytes += bytes;
                last.files += files;
            }
            _ => seconds.push_back(Second {
                index,
                bytes,
                files,
            }),
        }
        let oldest = index.saturating_sub(WINDOW.as_secs());
        while seconds.front().is_some_and(|first| first.index < oldest) {
            seconds.pop_front();
        }
        // Forget sources that stopped hashing a while ago.
        sources.retain(|_, seconds| seconds.back().is_some_and(|last| last.index >= oldest));
    }

    /// The source's speed over the recent window, or `None` while there is
    /// too little recent activity to estimate it.
    #[must_use]
    pub fn throughput(&self, source: Uuid, now: Instant) -> Option<Throughput> {
        let sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        self.speed(sources.get(&source)?, now)
    }

    /// Every source with a current speed.
    #[must_use]
    pub fn active(&self, now: Instant) -> Vec<(Uuid, Throughput)> {
        let sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        sources
            .iter()
            .filter_map(|(source, seconds)| Some((*source, self.speed(seconds, now)?)))
            .collect()
    }

    fn speed(&self, seconds: &VecDeque<Second>, now: Instant) -> Option<Throughput> {
        let current = self.second(now);
        let oldest = current.saturating_sub(WINDOW.as_secs());
        let recent = seconds.iter().filter(|second| second.index >= oldest);
        let (mut first, mut last, mut bytes, mut files) = (None, 0, 0, 0);
        for second in recent {
            first.get_or_insert(second.index);
            last = second.index;
            bytes += second.bytes;
            files += second.files;
        }
        let first = first?;
        if current.saturating_sub(last) >= IDLE.as_secs() {
            return None;
        }
        // From the start of the first second to now.
        let span = (now - self.origin).as_secs_f64() - first as f64;
        if span < MIN_SPAN.as_secs_f64() || bytes == 0 {
            return None;
        }
        Some(Throughput {
            bytes_per_second: bytes as f64 / span,
            files_per_second: files as f64 / span,
        })
    }

    fn second(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.origin).as_secs()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use uuid::Uuid;

    use super::HashThroughput;

    const SOURCE: Uuid = Uuid::from_u128(1);

    fn at(origin: Instant, seconds: f64) -> Instant {
        origin + Duration::from_secs_f64(seconds)
    }

    #[test]
    fn speed_needs_ten_seconds_of_activity() {
        let origin = Instant::now();
        let meter = HashThroughput::new(origin);
        for second in 0..5 {
            meter.record_bytes(SOURCE, at(origin, f64::from(second)), 100);
        }
        assert_eq!(meter.throughput(SOURCE, at(origin, 5.0)), None);
        for second in 5..20 {
            meter.record_bytes(SOURCE, at(origin, f64::from(second)), 100);
            meter.record_file(SOURCE, at(origin, f64::from(second)));
        }
        let speed = meter.throughput(SOURCE, at(origin, 20.0)).unwrap();
        assert!((speed.bytes_per_second - 100.0).abs() < 1e-9, "{speed:?}");
        assert!((speed.files_per_second - 0.75).abs() < 1e-9, "{speed:?}");
    }

    #[test]
    fn only_the_recent_window_counts() {
        let origin = Instant::now();
        let meter = HashThroughput::new(origin);
        // A fast start falls out of the window; the steady rate remains.
        meter.record_bytes(SOURCE, origin, 1_000_000);
        for second in 1..=60 {
            meter.record_bytes(SOURCE, at(origin, f64::from(second)), 50);
        }
        let speed = meter.throughput(SOURCE, at(origin, 61.0)).unwrap();
        assert!((speed.bytes_per_second - 50.0).abs() < 2.0, "{speed:?}");
    }

    #[test]
    fn stopped_hashing_has_no_speed() {
        let origin = Instant::now();
        let meter = HashThroughput::new(origin);
        for second in 0..20 {
            meter.record_bytes(SOURCE, at(origin, f64::from(second)), 100);
        }
        assert!(meter.throughput(SOURCE, at(origin, 20.0)).is_some());
        assert_eq!(meter.throughput(SOURCE, at(origin, 40.0)), None);
    }

    #[test]
    fn late_samples_join_the_latest_second() {
        let origin = Instant::now();
        let meter = HashThroughput::new(origin);
        meter.record_bytes(SOURCE, at(origin, 3.0), 10);
        meter.record_bytes(SOURCE, at(origin, 2.5), 5);
        let sources = meter.sources.lock().unwrap();
        assert_eq!(sources[&SOURCE].len(), 1);
        assert_eq!(sources[&SOURCE][0].bytes, 15);
    }

    #[test]
    fn each_source_has_its_own_speed() {
        let origin = Instant::now();
        let meter = HashThroughput::new(origin);
        let other = Uuid::from_u128(2);
        for second in 0..20 {
            meter.record_bytes(SOURCE, at(origin, f64::from(second)), 200);
            meter.record_bytes(other, at(origin, f64::from(second)), 20);
        }
        let now = at(origin, 20.0);
        let mut active = meter.active(now);
        active.sort_by_key(|(source, _)| *source);
        assert_eq!(active.len(), 2);
        assert!((active[0].1.bytes_per_second - 200.0).abs() < 1e-9);
        assert!((active[1].1.bytes_per_second - 20.0).abs() < 1e-9);
        // A source idle past the window is forgotten.
        meter.record_bytes(SOURCE, at(origin, 60.0), 1);
        assert!(!meter.sources.lock().unwrap().contains_key(&other));
    }
}
