//! Runner behavior against the real SQLite writer actor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use loupe_core::{JobKind, JobRepository, JobState, PathKey};
use loupe_db::{Database, DatabaseWriter};
use loupe_jobs::{
    Clock, JobContext, JobHandler, JobOutcome, JobRunner, RunnerConfig, RunnerError,
    shutdown_channel,
};
use uuid::Uuid;

#[derive(Default)]
struct ManualClock(AtomicI64);

impl ManualClock {
    fn advance(&self, seconds: i64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn config() -> RunnerConfig {
    RunnerConfig {
        lease_seconds: 60,
        heartbeat: Duration::from_millis(20),
        idle_poll: Duration::from_millis(10),
        recovery_interval: Duration::from_millis(50),
    }
}

struct Harness {
    _directory: tempfile::TempDir,
    writer: DatabaseWriter,
    clock: Arc<ManualClock>,
}

fn open_writer(directory: &tempfile::TempDir) -> DatabaseWriter {
    let database = Database::open(&directory.path().join("jobs.sqlite")).unwrap();
    DatabaseWriter::spawn(database).unwrap().0
}

impl Harness {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let writer = open_writer(&directory);
        Self {
            _directory: directory,
            writer,
            clock: Arc::new(ManualClock::default()),
        }
    }

    fn runner(&self) -> JobRunner<DatabaseWriter> {
        JobRunner::with_clock(self.writer.clone(), config(), self.clock.clone()).unwrap()
    }

    async fn enqueue(&self, kind: JobKind, key: &str) -> Uuid {
        let key = key.to_owned();
        let now = self.clock.now();
        self.writer
            .call(move |db| db.enqueue_job(kind, &key, "{}", now))
            .await
            .unwrap()
            .unwrap()
    }

    async fn state(&self, id: Uuid) -> JobState {
        self.writer
            .call(move |db| db.job_state(id))
            .await
            .unwrap()
            .unwrap()
            .unwrap()
    }

    async fn error(&self, id: Uuid) -> Option<String> {
        self.writer
            .call(move |db| db.last_job_error(id))
            .await
            .unwrap()
            .unwrap()
    }

    fn attempts(&self, id: Uuid) -> i64 {
        rusqlite::Connection::open(self._directory.path().join("jobs.sqlite"))
            .unwrap()
            .query_row(
                "SELECT attempts FROM jobs WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .unwrap()
    }

    async fn wait_for(&self, id: Uuid, expected: JobState) {
        for _ in 0..500 {
            if self.state(id).await == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "job {id} never reached {expected:?}; it is {:?}",
            self.state(id).await
        );
    }
}

struct Recording<F> {
    active: AtomicUsize,
    peak: AtomicUsize,
    runs: AtomicUsize,
    outcome: F,
}

impl<F: Fn(&JobContext, usize) -> JobOutcome + Send + Sync + 'static> Recording<F> {
    fn new(outcome: F) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            runs: AtomicUsize::new(0),
            outcome,
        })
    }
}

impl<F: Fn(&JobContext, usize) -> JobOutcome + Send + Sync + 'static> JobHandler for Recording<F> {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let run = self.runs.fetch_add(1, Ordering::SeqCst);
        let outcome = (self.outcome)(context, run);
        self.active.fetch_sub(1, Ordering::SeqCst);
        outcome
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runs_each_kind_with_its_own_bounded_concurrency() {
    let harness = Harness::new();
    let hashing = Recording::new(|_, _| {
        std::thread::sleep(Duration::from_millis(15));
        JobOutcome::Completed
    });
    let previews = Recording::new(|_, _| JobOutcome::Completed);
    let mut runner = harness.runner();
    runner
        .register(JobKind::FullFileHashing, 2, hashing.clone())
        .unwrap();
    runner
        .register(JobKind::PreviewGeneration, 1, previews.clone())
        .unwrap();
    let mut ids = Vec::new();
    for index in 0..8 {
        ids.push(
            harness
                .enqueue(JobKind::FullFileHashing, &format!("h{index}"))
                .await,
        );
    }
    let preview = harness.enqueue(JobKind::PreviewGeneration, "p").await;
    let unhandled = harness.enqueue(JobKind::AiAnalysis, "a").await;

    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    for id in ids.iter().chain([&preview]) {
        harness.wait_for(*id, JobState::Completed).await;
    }
    trigger.shutdown();
    running.await.unwrap();

    assert_eq!(hashing.runs.load(Ordering::SeqCst), 8);
    assert_eq!(hashing.peak.load(Ordering::SeqCst), 2);
    assert_eq!(previews.runs.load(Ordering::SeqCst), 1);
    assert_eq!(harness.state(unhandled).await, JobState::Queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transient_failures_retry_with_backoff_and_permanent_ones_stop() {
    let harness = Harness::new();
    let flaky = Recording::new(|_, run| {
        if run == 0 {
            JobOutcome::Retry("source busy".to_owned())
        } else {
            JobOutcome::Completed
        }
    });
    let broken = Recording::new(|_, _| JobOutcome::Failed("unsupported camera".to_owned()));
    let mut runner = harness.runner();
    runner
        .register(JobKind::FullFileHashing, 1, flaky.clone())
        .unwrap();
    runner
        .register(JobKind::PreviewGeneration, 1, broken.clone())
        .unwrap();
    let retried = harness.enqueue(JobKind::FullFileHashing, "retry").await;
    let failed = harness.enqueue(JobKind::PreviewGeneration, "fail").await;

    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(failed, JobState::Failed).await;
    assert_eq!(
        harness.error(failed).await.as_deref(),
        Some("unsupported camera")
    );

    // The retry waits for its one-second backoff in the queue's clock.
    harness.wait_for(retried, JobState::Queued).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(flaky.runs.load(Ordering::SeqCst), 1);
    harness.clock.advance(1);
    harness.wait_for(retried, JobState::Completed).await;
    assert_eq!(harness.error(retried).await.as_deref(), Some("source busy"));

    trigger.shutdown();
    running.await.unwrap();
    assert_eq!(broken.runs.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_running_job_interrupts_its_handler() {
    let harness = Harness::new();
    let long_running = Recording::new(|context, _| {
        while !context.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        JobOutcome::Interrupted
    });
    let mut runner = harness.runner();
    runner
        .register(JobKind::AiAnalysis, 1, long_running.clone())
        .unwrap();
    let writer = harness.writer.clone();
    runner.set_cancel_callback(move |claim, now| {
        let writer = writer.clone();
        async move {
            writer
                .call(move |db| db.cancel_claimed_job(&claim, now))
                .await
                .is_ok_and(|result| result.unwrap_or(false))
        }
    });
    let control = runner.control();
    let id = harness.enqueue(JobKind::AiAnalysis, "long").await;
    assert!(!control.cancel(id));

    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(id, JobState::Running).await;
    // The claim is persisted before the runner registers the running job.
    while control.running_jobs(JobKind::AiAnalysis).is_empty() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(control.running_jobs(JobKind::AiAnalysis).len(), 1);
    assert!(!control.cancel(Uuid::new_v4()));
    assert!(control.cancel(id));
    while long_running.active.load(Ordering::SeqCst) != 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    harness.wait_for(id, JobState::Cancelled).await;
    assert_eq!(harness.attempts(id), 1);
    trigger.shutdown();
    running.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_kind_waits_while_other_kind_runs_and_resume_wakes_it() {
    let harness = Harness::new();
    let analysis = Recording::new(|_, _| JobOutcome::Completed);
    let hashing = Recording::new(|_, _| JobOutcome::Completed);
    let mut runner = JobRunner::with_clock(
        harness.writer.clone(),
        RunnerConfig {
            idle_poll: Duration::from_secs(30),
            ..config()
        },
        harness.clock.clone(),
    )
    .unwrap();
    runner
        .register(JobKind::AiAnalysis, 1, analysis.clone())
        .unwrap();
    runner
        .register(JobKind::FullFileHashing, 1, hashing.clone())
        .unwrap();
    let control = runner.control();
    control.set_kind_paused(JobKind::AiAnalysis, true);
    let analysis_id = harness.enqueue(JobKind::AiAnalysis, "paused").await;
    let hash_id = harness.enqueue(JobKind::FullFileHashing, "active").await;
    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(hash_id, JobState::Completed).await;
    assert!(control.is_kind_paused(JobKind::AiAnalysis));
    assert_eq!(harness.state(analysis_id).await, JobState::Queued);
    assert_eq!(analysis.runs.load(Ordering::SeqCst), 0);
    control.set_kind_paused(JobKind::AiAnalysis, false);
    tokio::time::timeout(
        Duration::from_secs(2),
        harness.wait_for(analysis_id, JobState::Completed),
    )
    .await
    .unwrap();
    assert_eq!(hashing.runs.load(Ordering::SeqCst), 1);
    trigger.shutdown();
    running.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_does_not_interrupt_running_job() {
    let harness = Harness::new();
    let release = Arc::new(AtomicBool::new(false));
    let ready = release.clone();
    let handler = Recording::new(move |context, _| {
        while !ready.load(Ordering::SeqCst) {
            assert!(!context.is_cancelled());
            std::thread::sleep(Duration::from_millis(2));
        }
        JobOutcome::Completed
    });
    let mut runner = harness.runner();
    runner.register(JobKind::AiAnalysis, 1, handler).unwrap();
    let control = runner.control();
    let first = harness.enqueue(JobKind::AiAnalysis, "first").await;
    let second = harness.enqueue(JobKind::AiAnalysis, "second").await;
    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(first, JobState::Running).await;
    while control.running_jobs(JobKind::AiAnalysis).is_empty() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    control.set_kind_paused(JobKind::AiAnalysis, true);
    release.store(true, Ordering::SeqCst);
    harness.wait_for(first, JobState::Completed).await;
    assert_eq!(harness.state(second).await, JobState::Queued);
    assert!(control.running_jobs(JobKind::AiAnalysis).is_empty());
    trigger.shutdown();
    running.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupting_a_paused_source_requeues_only_its_running_jobs() {
    let harness = Harness::new();
    let long_running = Recording::new(|context, _| {
        while !context.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        JobOutcome::Interrupted
    });
    let mut runner = harness.runner();
    runner
        .register(JobKind::FullFileHashing, 2, long_running.clone())
        .unwrap();
    let control = runner.control();
    let (source, paused, other) = harness
        .writer
        .call(|db| {
            let mut add = |path: &str| {
                db.add_source(&PathKey::from_bytes(path.as_bytes().to_vec()), path)
                    .unwrap()
            };
            let (source, elsewhere) = (add("/paused"), add("/other"));
            let mut job = |source: Uuid| {
                let payload = format!(r#"{{"source_id":"{source}"}}"#);
                db.enqueue_job(JobKind::FullFileHashing, &payload, &payload, 0)
                    .unwrap()
            };
            (source, job(source), job(elsewhere))
        })
        .await
        .unwrap();

    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(paused, JobState::Running).await;
    harness.wait_for(other, JobState::Running).await;
    harness
        .writer
        .call(move |db| db.set_source_indexing_paused(source, true))
        .await
        .unwrap()
        .unwrap();
    let needle = source.to_string();
    assert_eq!(
        control.interrupt_matching(JobKind::FullFileHashing, |payload| payload
            .contains(&needle)),
        1
    );
    harness.wait_for(paused, JobState::Queued).await;
    // The paused source's job is skipped; the other keeps running.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(harness.state(paused).await, JobState::Queued);
    assert_eq!(harness.attempts(paused), 0);
    assert_eq!(harness.state(other).await, JobState::Running);
    assert_eq!(long_running.runs.load(Ordering::SeqCst), 2);
    trigger.shutdown();
    running.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_requeues_interrupted_work_without_consuming_an_attempt() {
    let harness = Harness::new();
    let long_running = Recording::new(|context, _| {
        while !context.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        JobOutcome::Interrupted
    });
    let mut runner = harness.runner();
    runner
        .register(JobKind::FullFileHashing, 1, long_running)
        .unwrap();
    let id = harness
        .enqueue(JobKind::FullFileHashing, "interrupted")
        .await;

    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(id, JobState::Running).await;
    trigger.shutdown();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("runner stops after its handlers do")
        .unwrap();
    assert_eq!(harness.state(id).await, JobState::Queued);
    let now = harness.clock.now();
    let claim = harness
        .writer
        .claim_job_of_kind(JobKind::FullFileHashing, now, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.attempt, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_leases_from_a_crash_are_recovered_and_rerun() {
    let harness = Harness::new();
    let id = harness.enqueue(JobKind::FullFileHashing, "crashed").await;
    // A previous process claimed the job and died.
    let orphaned = harness
        .writer
        .claim_job_of_kind(JobKind::FullFileHashing, 0, 5)
        .await
        .unwrap()
        .unwrap();
    harness.clock.advance(10);

    let handler = Recording::new(|_, _| JobOutcome::Completed);
    let mut runner = harness.runner();
    runner
        .register(JobKind::FullFileHashing, 1, handler.clone())
        .unwrap();
    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    harness.wait_for(id, JobState::Completed).await;
    trigger.shutdown();
    running.await.unwrap();
    assert_eq!(handler.runs.load(Ordering::SeqCst), 1);
    // The crashed worker's token can no longer change the job.
    assert!(!harness.writer.complete_job(orphaned, 10).await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panicking_handler_is_recorded_as_a_transient_failure() {
    let harness = Harness::new();
    let panicking = Recording::new(|_, _| -> JobOutcome { panic!("decoder bug") });
    let mut runner = harness.runner();
    runner
        .register(JobKind::PreviewGeneration, 1, panicking)
        .unwrap();
    let id = harness.enqueue(JobKind::PreviewGeneration, "panics").await;
    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    for _ in 0..500 {
        if harness.error(id).await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    trigger.shutdown();
    running.await.unwrap();
    assert_eq!(harness.error(id).await.as_deref(), Some("handler panicked"));
    assert_eq!(harness.state(id).await, JobState::Queued);
}

#[tokio::test]
async fn waking_the_runner_skips_the_idle_poll() {
    let harness = Harness::new();
    let handler = Recording::new(|_, _| JobOutcome::Completed);
    let slow_poll = RunnerConfig {
        idle_poll: Duration::from_secs(30),
        ..config()
    };
    let mut runner =
        JobRunner::with_clock(harness.writer.clone(), slow_poll, harness.clock.clone()).unwrap();
    runner
        .register(JobKind::FullFileHashing, 1, handler)
        .unwrap();
    let waker = runner.waker();
    let (trigger, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let id = harness.enqueue(JobKind::FullFileHashing, "woken").await;
    waker.wake();
    tokio::time::timeout(
        Duration::from_secs(5),
        harness.wait_for(id, JobState::Completed),
    )
    .await
    .unwrap();
    trigger.shutdown();
    running.await.unwrap();
}

#[test]
fn invalid_registrations_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let harness_writer = open_writer(&directory);
    let too_slow = RunnerConfig {
        lease_seconds: 1,
        heartbeat: Duration::from_secs(1),
        ..config()
    };
    assert!(matches!(
        JobRunner::new(harness_writer.clone(), too_slow),
        Err(RunnerError::HeartbeatTooSlow)
    ));
    let mut runner = JobRunner::new(harness_writer, config()).unwrap();
    let handler = Recording::new(|_, _| JobOutcome::Completed);
    assert_eq!(
        runner.register(JobKind::AiAnalysis, 0, handler.clone()),
        Err(RunnerError::ZeroConcurrency)
    );
    runner
        .register(JobKind::AiAnalysis, 1, handler.clone())
        .unwrap();
    assert_eq!(
        runner.register(JobKind::AiAnalysis, 1, handler),
        Err(RunnerError::DuplicateKind(JobKind::AiAnalysis))
    );
}
