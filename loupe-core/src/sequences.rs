//! Interval sequences, such as timelapses, found from capture metadata alone
//! (ADR 0019).
//!
//! A sequence is a run of frames from one camera, lens, and focal length
//! whose capture times advance at a steady interval. The interval may drift
//! gradually, as it does when exposure is ramped through a sunset, because
//! each gap is compared with the median of the gaps just before it. A short
//! pause between two runs with the same setup, such as changing a battery,
//! joins them. Camera clocks record whole seconds, so sub-second bursts are
//! never sequences.

use uuid::Uuid;

/// Fewest frames a sequence needs; shorter runs are ordinary bursts.
pub const MIN_SEQUENCE_FRAMES: usize = 20;
/// Longest gap between two frames of one sequence.
const MAX_INTERVAL_SECONDS: i64 = 600;
/// How far a gap may stray from the recent median, as a fraction of it.
const INTERVAL_TOLERANCE: f64 = 0.25;
/// Gaps that set the recent median; few enough to follow a ramp.
const RECENT_GAPS: usize = 5;
/// Runs join across a pause of up to this many of their longer interval…
const PAUSE_INTERVALS: f64 = 3.0;
/// …or this many seconds, whichever is longer.
const MIN_PAUSE_SECONDS: f64 = 60.0;
/// Only runs this long take part in a join, so stray shots never chain.
const MIN_JOINED_RUN_FRAMES: usize = 5;
/// Runs join only when their intervals are within this ratio.
const MAX_JOINED_INTERVAL_RATIO: f64 = 2.0;

/// The capture metadata of one logical image.
#[derive(Clone, Debug, PartialEq)]
pub struct SequenceFrame {
    pub asset_id: Uuid,
    /// Make and model.
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length_mm: Option<f32>,
    /// Seconds since the epoch, as the camera recorded it.
    pub captured_at: i64,
    pub shutter_seconds: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sequence {
    /// The first frame's asset, which identifies the sequence.
    pub id: Uuid,
    /// Frames in capture order.
    pub asset_ids: Vec<Uuid>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length_mm: Option<f32>,
    pub started_at: i64,
    pub ended_at: i64,
    /// Median gap between frames, leaving out pauses.
    pub interval_seconds: f64,
    pub shortest_shutter_seconds: Option<f32>,
    pub longest_shutter_seconds: Option<f32>,
}

/// Every sequence among `frames`, newest first.
#[must_use]
pub fn detect_sequences(mut frames: Vec<SequenceFrame>) -> Vec<Sequence> {
    frames.sort_by(|left, right| {
        (
            &left.camera,
            &left.lens,
            focal_key(left),
            left.captured_at,
            left.asset_id,
        )
            .cmp(&(
                &right.camera,
                &right.lens,
                focal_key(right),
                right.captured_at,
                right.asset_id,
            ))
    });
    let mut sequences: Vec<Sequence> = merge(runs(&frames))
        .into_iter()
        .filter(|run| run.frames.len() >= MIN_SEQUENCE_FRAMES)
        .map(|run| sequence(&run))
        .collect();
    sequences.sort_by(|left, right| (right.started_at, right.id).cmp(&(left.started_at, left.id)));
    sequences
}

/// Consecutive frames, with the gaps between them that count as intervals.
struct Run<'a> {
    frames: Vec<&'a SequenceFrame>,
    gaps: Vec<i64>,
}

impl Run<'_> {
    fn interval(&self) -> Option<f64> {
        median(&self.gaps)
    }
}

fn focal_key(frame: &SequenceFrame) -> Option<u32> {
    frame.focal_length_mm.map(f32::to_bits)
}

fn same_setup(left: &SequenceFrame, right: &SequenceFrame) -> bool {
    left.camera == right.camera && left.lens == right.lens && focal_key(left) == focal_key(right)
}

fn steady(recent: &[i64], gap: i64) -> bool {
    match median(recent) {
        // Two frames say nothing about the interval yet.
        None => true,
        Some(median) => {
            let allowed = (median * INTERVAL_TOLERANCE).max(1.0);
            (gap as f64 - median).abs() <= allowed
        }
    }
}

/// Split sorted frames wherever the setup changes or the interval breaks.
fn runs(frames: &[SequenceFrame]) -> Vec<Run<'_>> {
    let mut runs: Vec<Run<'_>> = Vec::new();
    for frame in frames {
        if let Some(run) = runs.last_mut() {
            let previous = run.frames[run.frames.len() - 1];
            let gap = frame.captured_at - previous.captured_at;
            let recent = &run.gaps[run.gaps.len().saturating_sub(RECENT_GAPS)..];
            if same_setup(previous, frame)
                && (1..=MAX_INTERVAL_SECONDS).contains(&gap)
                && steady(recent, gap)
            {
                run.frames.push(frame);
                run.gaps.push(gap);
                continue;
            }
        }
        runs.push(Run {
            frames: vec![frame],
            gaps: Vec::new(),
        });
    }
    runs
}

/// Join neighbouring runs with the same setup across a short pause. The
/// pause itself is not an interval.
fn merge(runs: Vec<Run<'_>>) -> Vec<Run<'_>> {
    let mut merged: Vec<Run<'_>> = Vec::new();
    for run in runs {
        if let Some(current) = merged.last_mut() {
            if joins(current, &run) {
                current.frames.extend(run.frames);
                current.gaps.extend(run.gaps);
                continue;
            }
        }
        merged.push(run);
    }
    merged
}

fn joins(current: &Run<'_>, next: &Run<'_>) -> bool {
    let last = current.frames[current.frames.len() - 1];
    let first = next.frames[0];
    let (Some(left), Some(right)) = (current.interval(), next.interval()) else {
        return false;
    };
    let pause = (first.captured_at - last.captured_at) as f64;
    let longer = left.max(right);
    current.frames.len() >= MIN_JOINED_RUN_FRAMES
        && next.frames.len() >= MIN_JOINED_RUN_FRAMES
        && same_setup(last, first)
        && longer <= left.min(right) * MAX_JOINED_INTERVAL_RATIO
        && pause > 0.0
        && pause <= (longer * PAUSE_INTERVALS).max(MIN_PAUSE_SECONDS)
}

fn sequence(run: &Run<'_>) -> Sequence {
    let first = run.frames[0];
    let last = run.frames[run.frames.len() - 1];
    let shutters = run.frames.iter().filter_map(|frame| frame.shutter_seconds);
    Sequence {
        id: first.asset_id,
        asset_ids: run.frames.iter().map(|frame| frame.asset_id).collect(),
        camera: first.camera.clone(),
        lens: first.lens.clone(),
        focal_length_mm: first.focal_length_mm,
        started_at: first.captured_at,
        ended_at: last.captured_at,
        interval_seconds: run.interval().unwrap_or(0.0),
        shortest_shutter_seconds: shutters.clone().reduce(f32::min),
        longest_shutter_seconds: shutters.reduce(f32::max),
    }
}

fn median(values: &[i64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    Some(if sorted.len() % 2 == 0 {
        (sorted[middle - 1] + sorted[middle]) as f64 / 2.0
    } else {
        sorted[middle] as f64
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(camera: &str, captured_at: i64) -> SequenceFrame {
        SequenceFrame {
            asset_id: Uuid::new_v4(),
            camera: Some(camera.to_owned()),
            lens: Some("24mm".to_owned()),
            focal_length_mm: Some(24.0),
            captured_at,
            shutter_seconds: Some(10.0),
        }
    }

    /// `count` frames from `start`, each `interval` seconds apart.
    fn steady_run(camera: &str, start: i64, interval: i64, count: i64) -> Vec<SequenceFrame> {
        (0..count)
            .map(|index| frame(camera, start + index * interval))
            .collect()
    }

    #[test]
    fn a_steady_run_is_one_sequence_in_capture_order() {
        let frames = steady_run("A", 1_000, 13, 30);
        let expected: Vec<Uuid> = frames.iter().map(|frame| frame.asset_id).collect();
        let mut shuffled = frames;
        shuffled.reverse();
        let sequences = detect_sequences(shuffled);
        assert_eq!(sequences.len(), 1);
        let sequence = &sequences[0];
        assert_eq!(sequence.asset_ids, expected);
        assert_eq!(sequence.id, expected[0]);
        assert_eq!(sequence.started_at, 1_000);
        assert_eq!(sequence.ended_at, 1_000 + 29 * 13);
        assert!((sequence.interval_seconds - 13.0).abs() < f64::EPSILON);
        assert_eq!(sequence.shortest_shutter_seconds, Some(10.0));
    }

    #[test]
    fn short_runs_and_irregular_shooting_are_not_sequences() {
        assert!(detect_sequences(steady_run("A", 0, 5, 19)).is_empty());
        // Handheld shooting: gaps that never settle.
        let mut time = 0;
        let irregular: Vec<_> = [3, 40, 7, 90, 2, 15, 60, 4, 33, 8]
            .iter()
            .cycle()
            .take(60)
            .map(|gap| {
                time += gap;
                frame("A", time)
            })
            .collect();
        assert!(detect_sequences(irregular).is_empty());
        // Several frames in the same second are a burst, not an interval.
        let burst: Vec<_> = (0..40).map(|index| frame("A", index / 8)).collect();
        assert!(detect_sequences(burst).is_empty());
    }

    #[test]
    fn a_ramped_interval_stays_one_sequence() {
        // Exposure ramped through dusk: 15 s growing to 25 s.
        let mut time = 0;
        let mut frames = Vec::new();
        for index in 0..60 {
            frames.push(frame("A", time));
            time += 15 + index / 6;
        }
        let sequences = detect_sequences(frames);
        assert_eq!(sequences.len(), 1);
        assert_eq!(sequences[0].asset_ids.len(), 60);
    }

    #[test]
    fn a_short_pause_joins_runs_and_a_long_one_splits_them() {
        let mut frames = steady_run("A", 0, 17, 25);
        // A 40 s battery change, then the same interval again.
        let resume = 24 * 17 + 40;
        frames.extend(steady_run("A", resume, 17, 25));
        let sequences = detect_sequences(frames);
        assert_eq!(sequences.len(), 1);
        assert_eq!(sequences[0].asset_ids.len(), 50);
        assert!((sequences[0].interval_seconds - 17.0).abs() < f64::EPSILON);

        let mut frames = steady_run("A", 0, 17, 25);
        frames.extend(steady_run("A", 24 * 17 + 900, 17, 25));
        assert_eq!(detect_sequences(frames).len(), 2);
    }

    #[test]
    fn cameras_and_focal_lengths_are_kept_apart() {
        // Two bodies shooting interleaved timelapses of the same night.
        let mut frames = steady_run("A", 0, 10, 30);
        frames.extend(steady_run("B", 3, 10, 30));
        let mut sequences = detect_sequences(frames);
        sequences.sort_by_key(|sequence| sequence.started_at);
        assert_eq!(sequences.len(), 2);
        assert_eq!(sequences[0].camera.as_deref(), Some("A"));
        assert_eq!(sequences[1].camera.as_deref(), Some("B"));

        // Zooming in starts a new run; each half is too short alone.
        let mut frames = steady_run("A", 0, 10, 15);
        let mut zoomed = steady_run("A", 150, 10, 15);
        for frame in &mut zoomed {
            frame.focal_length_mm = Some(50.0);
        }
        frames.extend(zoomed);
        assert!(detect_sequences(frames).is_empty());
    }

    #[test]
    fn sequences_are_listed_newest_first() {
        let mut frames = steady_run("A", 0, 10, 20);
        frames.extend(steady_run("A", 100_000, 10, 20));
        let sequences = detect_sequences(frames);
        assert_eq!(sequences[0].started_at, 100_000);
        assert_eq!(sequences[1].started_at, 0);
    }
}
