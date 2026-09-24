//! Persistent job runner (implementation plan §7.1).
//!
//! SQLite is authoritative: workers claim leased jobs from a
//! [`JobRepository`], run the kind's blocking handler on Tokio's blocking pool,
//! renew the lease while it runs, and record the outcome with the lease token.
//! Each kind has its own bounded worker pool. Expired leases left by a crash
//! are recovered at startup and periodically. On shutdown, running handlers
//! are asked to stop and interrupted jobs are returned to the queue without
//! consuming an attempt.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use loupe_core::{JobClaim, JobKind, JobRepository};
use thiserror::Error;
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};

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
        Ok(Self {
            repository,
            clock,
            config,
            pools: Vec::new(),
            waker: JobWaker::default(),
        })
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
        let claimed = shared
            .repository
            .claim_job_of_kind(kind, shared.clock.now(), shared.config.lease_seconds)
            .await;
        match claimed {
            Ok(Some(claim)) => execute(&shared, &handler, claim, &mut shutdown).await,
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
    if !lease_held {
        return;
    }
    let now = shared.clock.now();
    let repository = &shared.repository;
    let recorded = match result {
        Ok(JobOutcome::Completed) => repository.complete_job(claim, now).await,
        Ok(JobOutcome::Retry(message)) => repository.fail_job(claim, now, true, message).await,
        Ok(JobOutcome::Failed(message)) => repository.fail_job(claim, now, false, message).await,
        Ok(JobOutcome::Interrupted) => repository.release_job(claim, now).await,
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
