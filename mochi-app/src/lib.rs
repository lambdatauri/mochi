//! Dependency composition for the Mochi application.
//!
//! This crate wires the platform adapters, the SQLite writer, the indexer,
//! and the job runner together. The Tauri shell and its commands are added
//! here once the inference feasibility gate passes.

mod ai_commands;
mod ai_downloads;
pub mod analysis;
mod commands;
mod duplicates;
mod hashing;
pub mod ipc;
mod legacy_folders;
pub mod monitor;
pub mod plugins;
mod preview;
mod scanning;
mod sequences;
pub mod shell;
mod sources;
mod storage;

pub use hashing::{HashJobHandler, hash_limits};
pub use preview::{
    ConversionJobHandler, PreviewJobHandler, ProcessPreviewGenerator, WorkerCommand,
};
pub use scanning::ScanJobHandler;
pub use sources::{
    AddSourceError, AddedSource, FolderMatch, RelocateSourceError, SourceService, match_folder,
    source_volume,
};

use std::sync::Arc;

use mochi_cache::PreviewCache;
use mochi_core::JobKind;
use mochi_core::preview::PreviewGenerator;
use mochi_db::DatabaseWriter;
use mochi_indexer::{HashLimiter, HashLimits, HashThroughput, host_parallelism};
use mochi_jobs::{Clock, JobRunner, RunnerConfig, RunnerError};

/// Worker counts for the indexing job kinds.
#[derive(Clone, Debug)]
pub struct IndexingConcurrency {
    /// Sources reconciled at once.
    pub scans: usize,
    /// Hashing workers; streams are further bounded by `hash_limiter`.
    pub hashes: usize,
    /// Shared with the settings commands so a new limit applies at once.
    pub hash_limiter: Arc<HashLimiter>,
    /// Recent hashing speed, read by the dashboard.
    pub hash_throughput: Arc<HashThroughput>,
}

impl IndexingConcurrency {
    #[must_use]
    pub fn with_hash_limits(limits: HashLimits) -> Self {
        Self {
            scans: 1,
            // Enough workers for the most streams a user can choose, since the
            // limit can rise while running. A worker blocked on a busy volume
            // holds no stream, so one extra worker keeps another volume busy.
            hashes: HashLimits::max_streams(host_parallelism()).max(limits.global) + 1,
            hash_limiter: Arc::new(HashLimiter::new(limits)),
            hash_throughput: Arc::default(),
        }
    }
}

impl Default for IndexingConcurrency {
    fn default() -> Self {
        Self::with_hash_limits(HashLimits::default())
    }
}

/// Build a runner with the source-reconciliation and hashing pools registered,
/// and a [`SourceService`] that wakes it after scheduling work.
pub fn indexing_runner(
    writer: DatabaseWriter,
    config: RunnerConfig,
    clock: Arc<dyn Clock>,
    concurrency: IndexingConcurrency,
) -> Result<(JobRunner<DatabaseWriter>, SourceService), RunnerError> {
    let mut runner = JobRunner::with_clock(writer.clone(), config, clock.clone())?;
    let waker = runner.waker();
    runner.register(
        JobKind::SourceReconciliation,
        concurrency.scans,
        Arc::new(ScanJobHandler::new(
            writer.clone(),
            clock.clone(),
            waker.clone(),
        )),
    )?;
    runner.register(
        JobKind::FullFileHashing,
        concurrency.hashes,
        Arc::new(HashJobHandler::new(
            writer.clone(),
            concurrency.hash_limiter,
            concurrency.hash_throughput,
        )),
    )?;
    Ok((runner, SourceService::new(writer, clock, waker)))
}

/// At most two preview workers run at once (plan §5.1).
pub const PREVIEW_WORKERS: usize = 2;

/// Register the `preview_generation` pool and the one-worker
/// `preview_conversion` pool. Temporary files a crash left in the cache are
/// removed first, before any worker can create new ones.
pub fn register_previews(
    runner: &mut JobRunner<DatabaseWriter>,
    writer: DatabaseWriter,
    cache: PreviewCache,
    generator: Arc<dyn PreviewGenerator>,
) -> Result<(), RunnerError> {
    if let Err(error) = cache.sweep_temporary() {
        tracing::warn!(%error, "could not remove stale temporary previews");
    }
    runner.register(
        JobKind::PreviewGeneration,
        PREVIEW_WORKERS,
        Arc::new(PreviewJobHandler::new(
            writer.clone(),
            cache.clone(),
            generator.clone(),
        )),
    )?;
    // Conversions share the generator's worker limit and use one slot at most,
    // so new previews keep a worker while older ones are converted.
    runner.register(
        JobKind::PreviewConversion,
        1,
        Arc::new(ConversionJobHandler::new(writer, cache, generator)),
    )
}
