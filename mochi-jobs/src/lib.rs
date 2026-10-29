//! Persistent job runner (implementation plan §7.1).
//!
//! SQLite is authoritative: workers claim leased jobs from a
//! [`JobRepository`], run the kind's blocking handler on Tokio's blocking pool,
//! renew the lease while it runs, and record the outcome with the lease token.
//! Each kind has its own bounded worker pool. Expired leases left by a crash
//! are recovered at startup and periodically. On shutdown, running handlers
//! are asked to stop and interrupted jobs are returned to the queue without
//! consuming an attempt.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mochi_core::{JobClaim, JobKind, JobRepository};
use thiserror::Error;
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};
use uuid::Uuid;

/// Seconds in the job queue's clock.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> i64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            })
    }
}

/// Result of one handler run. Messages are persisted and shown to the user,
/// so they must not contain paths, credentials, or model output.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JobOutcome {
    Completed,
    /// Transient failure; retried with backoff until the attempt limit.
    Retry(String),
    /// Permanent failure.
    Failed(String),
    /// The handler stopped because [`JobContext::is_cancelled`] became true.
    Interrupted,
    /// The handler stopped after a user cancellation request.
    Cancelled,
}

/// What a handler sees while it runs.
#[derive(Debug)]
pub struct JobContext {
    claim: JobClaim,
    cancel: Arc<AtomicBool>,
}

impl JobContext {
    #[must_use]
    pub fn claim(&self) -> &JobClaim {
        &self.claim
    }

    /// Set on shutdown or when the lease is lost (for example because the
    /// user cancelled the job). Handlers should check it between units of work.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The flag itself, for APIs that poll an `AtomicBool`.
    #[must_use]
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }
}

/// Blocking work for one job kind. Handlers must be idempotent: a job can run
/// again after a crash, a lost lease, or a retry.
pub trait JobHandler: Send + Sync + 'static {
    fn run(&self, context: &JobContext) -> JobOutcome;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunnerConfig {
    pub lease_seconds: i64,
    /// Must be well below the lease so a slow renewal does not lose it.
    pub heartbeat: Duration,
    /// Poll interval when no job is ready and nobody wakes the pool.
    pub idle_poll: Duration,
    pub recovery_interval: Duration,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            lease_seconds: 60,
            heartbeat: Duration::from_secs(15),
            idle_poll: Duration::from_secs(1),
            recovery_interval: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum RunnerError {
    #[error("a handler is already registered for {0:?}")]
    DuplicateKind(JobKind),
    #[error("worker concurrency must be at least one")]
    ZeroConcurrency,
    #[error("the heartbeat must be shorter than the lease")]
    HeartbeatTooSlow,
}

/// Stops a running [`JobRunner`].
#[derive(Clone, Debug)]
pub struct ShutdownTrigger(Arc<watch::Sender<bool>>);

impl ShutdownTrigger {
    pub fn shutdown(&self) {
        self.0.send_replace(true);
    }
}

#[derive(Clone, Debug)]
pub struct ShutdownSignal(watch::Receiver<bool>);

impl ShutdownSignal {
    fn is_set(&self) -> bool {
        *self.0.borrow()
    }

    async fn wait(&mut self) {
        // An error means every trigger was dropped; treat that as shutdown.
        let _ = self.0.wait_for(|stopped| *stopped).await;
    }
}

#[must_use]
pub fn shutdown_channel() -> (ShutdownTrigger, ShutdownSignal) {
    let (sender, receiver) = watch::channel(false);
    (ShutdownTrigger(Arc::new(sender)), ShutdownSignal(receiver))
}

/// Wakes idle workers after new jobs are persisted.
#[derive(Clone, Debug, Default)]
pub struct JobWaker(Arc<Notify>);

impl JobWaker {
    pub fn wake(&self) {
        self.0.notify_waiters();
    }
}

type CancelFuture = Pin<Box<dyn Future<Output = bool> + Send>>;
type CancelCallback = Arc<dyn Fn(JobClaim, i64) -> CancelFuture + Send + Sync>;

struct RunningJob {
    kind: JobKind,
    payload_json: String,
    started: Instant,
    cancel: Arc<AtomicBool>,
    requested: bool,
}

#[derive(Default)]
struct ControlState {
    paused: HashSet<JobKind>,
    running: HashMap<Uuid, RunningJob>,
}

/// Runtime controls retained by command handlers after [`JobRunner::run`] starts.
#[derive(Clone, Default)]
pub struct RunnerControl {
    state: Arc<Mutex<ControlState>>,
    waker: JobWaker,
    can_cancel: Arc<AtomicBool>,
}

impl RunnerControl {
    pub fn set_kind_paused(&self, kind: JobKind, paused: bool) {
        let mut state = self.state.lock().unwrap();
        if paused {
            state.paused.insert(kind);
        } else {
            state.paused.remove(&kind);
        }
        drop(state);
        if !paused {
            self.waker.wake();
        }
    }

    #[must_use]
    pub fn is_kind_paused(&self, kind: JobKind) -> bool {
        self.state.lock().unwrap().paused.contains(&kind)
    }

    /// Request cancellation of a running job. Queued and unknown IDs return false.
    /// The handler must cooperate by returning `Interrupted` or `Cancelled`.
    #[must_use]
    pub fn cancel(&self, job_id: Uuid) -> bool {
        if !self.can_cancel.load(Ordering::Relaxed) {
            return false;
        }
        let mut state = self.state.lock().unwrap();
        let Some(job) = state.running.get_mut(&job_id) else {
            return false;
        };
        job.requested = true;
        job.cancel.store(true, Ordering::Relaxed);
        true
    }

    /// Stop running jobs of `kind` whose payload matches, so they return to
    /// the queue without consuming an attempt. Unlike [`Self::cancel`], the
    /// jobs are not cancelled. Returns how many were asked to stop.
    pub fn interrupt_matching(&self, kind: JobKind, matches: impl Fn(&str) -> bool) -> usize {
        let state = self.state.lock().unwrap();
        let mut interrupted = 0;
        for job in state.running.values() {
            if job.kind == kind && matches(&job.payload_json) {
                job.cancel.store(true, Ordering::Relaxed);
                interrupted += 1;
            }
        }
        interrupted
    }

    #[must_use]
    pub fn running_jobs(&self, kind: JobKind) -> Vec<(Uuid, Instant)> {
        self.state
            .lock()
            .unwrap()
            .running
            .iter()
            .filter(|(_, job)| job.kind == kind)
            .map(|(id, job)| (*id, job.started))
            .collect()
    }
}

struct Pool {
    kind: JobKind,
    concurrency: usize,
    handler: Arc<dyn JobHandler>,
}

pub struct JobRunner<R: JobRepository> {
    repository: R,
    clock: Arc<dyn Clock>,
    config: RunnerConfig,
    pools: Vec<Pool>,
    waker: JobWaker,
    control: RunnerControl,
    cancel_callback: Option<CancelCallback>,
}

impl<R: JobRepository> JobRunner<R> {
    pub fn new(repository: R, config: RunnerConfig) -> Result<Self, RunnerError> {
        Self::with_clock(repository, config, Arc::new(SystemClock))
    }

    pub fn with_clock(
        repository: R,
        config: RunnerConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, RunnerError> {
        let lease = u64::try_from(config.lease_seconds).unwrap_or(0);
        if config.heartbeat >= Duration::from_secs(lease) {
            return Err(RunnerError::HeartbeatTooSlow);
        }
        let waker = JobWaker::default();
        Ok(Self {
            repository,
            clock,
            config,
            pools: Vec::new(),
            control: RunnerControl {
                waker: waker.clone(),
                ..RunnerControl::default()
            },
            waker,
            cancel_callback: None,
        })
    }

    /// Connect user cancellation to a lease-token-checked writer operation.
    /// The callback must atomically persist cancellation of the supplied claim
    /// only while its lease is valid, and return whether it did.
    /// A cancelled claim retains its consumed attempt; shutdown releases do not.
    pub fn set_cancel_callback<F, Fut>(&mut self, callback: F)
    where
        F: Fn(JobClaim, i64) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.cancel_callback = Some(Arc::new(move |claim, now| Box::pin(callback(claim, now))));
        self.control.can_cancel.store(true, Ordering::Relaxed);
    }

    #[must_use]
    pub fn control(&self) -> RunnerControl {
        self.control.clone()
    }

    pub fn register(
        &mut self,
        kind: JobKind,
        concurrency: usize,
        handler: Arc<dyn JobHandler>,
    ) -> Result<(), RunnerError> {
        if concurrency == 0 {
            return Err(RunnerError::ZeroConcurrency);
        }
        if self.pools.iter().any(|pool| pool.kind == kind) {
            return Err(RunnerError::DuplicateKind(kind));
        }
        self.pools.push(Pool {
            kind,
            concurrency,
            handler,
        });
        Ok(())
    }

    #[must_use]
    pub fn waker(&self) -> JobWaker {
        self.waker.clone()
    }

    #[must_use]
    pub fn kinds(&self) -> HashSet<JobKind> {
        self.pools.iter().map(|pool| pool.kind).collect()
    }

    /// Run until `shutdown` is triggered and every in-flight job has stopped.
    pub async fn run(self, shutdown: ShutdownSignal) {
        let shared = Arc::new(Shared {
            repository: self.repository,
            clock: self.clock,
            config: self.config,
            waker: self.waker,
            control: self.control,
            cancel_callback: self.cancel_callback,
        });
        shared.recover().await;
        let mut tasks = JoinSet::new();
        tasks.spawn(recovery_loop(shared.clone(), shutdown.clone()));
        for pool in self.pools {
            for _ in 0..pool.concurrency {
                tasks.spawn(worker(
                    shared.clone(),
                    pool.kind,
                    pool.handler.clone(),
                    shutdown.clone(),
                ));
            }
        }
        while tasks.join_next().await.is_some() {}
    }
}

struct Shared<R> {
    repository: R,
    clock: Arc<dyn Clock>,
    config: RunnerConfig,
    waker: JobWaker,
    control: RunnerControl,
    cancel_callback: Option<CancelCallback>,
}

impl<R: JobRepository> Shared<R> {
    async fn recover(&self) {
        match self
            .repository
            .recover_expired_leases(self.clock.now())
            .await
        {
            Ok(0) => {}
            Ok(recovered) => tracing::info!(recovered, "recovered expired job leases"),
            Err(error) => tracing::warn!(%error, "could not recover expired job leases"),
        }
    }
}

async fn recovery_loop<R: JobRepository>(shared: Arc<Shared<R>>, mut shutdown: ShutdownSignal) {
    let period = shared.config.recovery_interval;
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = ticks.tick() => shared.recover().await,
            () = shutdown.wait() => return,
        }
    }
}

async fn worker<R: JobRepository>(
    shared: Arc<Shared<R>>,
    kind: JobKind,
    handler: Arc<dyn JobHandler>,
    mut shutdown: ShutdownSignal,
) {
    while !shutdown.is_set() {
        // Register for wake-ups before claiming, so a job persisted between an
        // empty claim and the wait is not missed.
        let woken = shared.waker.0.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if shared.control.is_kind_paused(kind) {
            tokio::select! {
                () = woken => {}
                () = shutdown.wait() => return,
            }
            continue;
        }
        let claimed = shared
            .repository
            .claim_job_of_kind(kind, shared.clock.now(), shared.config.lease_seconds)
            .await;
        match claimed {
            Ok(Some(claim)) => {
                if shared.control.is_kind_paused(kind) {
                    if let Err(error) = shared
                        .repository
                        .release_job(claim, shared.clock.now())
                        .await
                    {
                        tracing::warn!(%error, "could not release paused job");
                    }
                    continue;
                }
                execute(&shared, &handler, claim, &mut shutdown).await;
            }
            Ok(None) => {
                tokio::select! {
                    () = woken => {}
                    () = sleep(shared.config.idle_poll) => {}
                    () = shutdown.wait() => return,
                }
            }
            Err(error) => {
                tracing::warn!(%error, kind = kind.as_str(), "could not claim a job");
                tokio::select! {
                    () = sleep(shared.config.idle_poll) => {}
                    () = shutdown.wait() => return,
                }
            }
        }
    }
}

async fn execute<R: JobRepository>(
    shared: &Shared<R>,
    handler: &Arc<dyn JobHandler>,
    claim: JobClaim,
    shutdown: &mut ShutdownSignal,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    shared.control.state.lock().unwrap().running.insert(
        claim.id,
        RunningJob {
            kind: claim.kind,
            payload_json: claim.payload_json.clone(),
            started: Instant::now(),
            cancel: cancel.clone(),
            requested: false,
        },
    );
    let context = JobContext {
        claim: claim.clone(),
        cancel: cancel.clone(),
    };
    let handler = handler.clone();
    let mut task = tokio::task::spawn_blocking(move || handler.run(&context));
    let period = shared.config.heartbeat;
    let mut heartbeat = interval_at(Instant::now() + period, period);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut lease_held = true;
    let mut stopping = false;

    let result = loop {
        tokio::select! {
            result = &mut task => break result,
            _ = heartbeat.tick(), if lease_held => {
                let renewed = shared
                    .repository
                    .renew_lease(claim.clone(), shared.clock.now(), shared.config.lease_seconds)
                    .await;
                match renewed {
                    Ok(true) => {}
                    Ok(false) => {
                        // Cancelled or reclaimed elsewhere; the outcome no longer belongs to us.
                        lease_held = false;
                        cancel.store(true, Ordering::Relaxed);
                    }
                    Err(error) => tracing::warn!(%error, "could not renew a job lease"),
                }
            }
            () = shutdown.wait(), if !stopping => {
                stopping = true;
                cancel.store(true, Ordering::Relaxed);
            }
        }
    };
    let requested = shared
        .control
        .state
        .lock()
        .unwrap()
        .running
        .remove(&claim.id)
        .is_some_and(|job| job.requested);
    if !lease_held {
        return;
    }
    let should_cancel = requested || matches!(&result, Ok(JobOutcome::Cancelled));
    let now = shared.clock.now();
    let repository = &shared.repository;
    let recorded = match result {
        Ok(JobOutcome::Completed) => repository.complete_job(claim, now).await,
        Ok(JobOutcome::Retry(message)) => repository.fail_job(claim, now, true, message).await,
        Ok(JobOutcome::Failed(message)) => repository.fail_job(claim, now, false, message).await,
        Ok(JobOutcome::Cancelled | JobOutcome::Interrupted) if should_cancel => {
            if let Some(callback) = &shared.cancel_callback {
                if callback(claim.clone(), now).await {
                    Ok(true)
                } else {
                    repository.release_job(claim, now).await
                }
            } else {
                repository.release_job(claim, now).await
            }
        }
        Ok(JobOutcome::Interrupted | JobOutcome::Cancelled) => {
            repository.release_job(claim, now).await
        }
        Err(_) => {
            repository
                .fail_job(claim, now, true, "handler panicked".to_owned())
                .await
        }
    };
    match recorded {
        Ok(true) => {}
        Ok(false) => tracing::debug!("job lease ended before its outcome was recorded"),
        Err(error) => tracing::warn!(%error, "could not record a job outcome"),
    }
}
