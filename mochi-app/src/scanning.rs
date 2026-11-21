//! The `source_reconciliation` job handler.

use std::path::Path;
use std::sync::Arc;

use mochi_db::{DatabaseWriter, DbError, SourceVolume, WriterError, scan_request_from_payload};
use mochi_indexer::{ReconcileError, ReconcileOutcome, SourceScan, reconcile_source};
use mochi_jobs::{Clock, JobContext, JobHandler, JobOutcome, JobWaker};
use mochi_platform::{
    NativeEntryClassifier, NativeFileIdentityProvider, NativePathCodec, path_from_key,
};

/// Walks one source per job and queues hashing for files without a reusable
/// verified hash. Wakes the hashing pool as soon as the walk finishes.
pub struct ScanJobHandler {
    writer: DatabaseWriter,
    clock: Arc<dyn Clock>,
    waker: JobWaker,
}

impl ScanJobHandler {
    #[must_use]
    pub fn new(writer: DatabaseWriter, clock: Arc<dyn Clock>, waker: JobWaker) -> Self {
        Self {
            writer,
            clock,
            waker,
        }
    }
}

impl ScanJobHandler {
    /// Remember the volume of a reachable root so the folder can be found
    /// again after a drive-letter change. A volume that cannot be read keeps
    /// the one already recorded.
    fn record_volume(&self, source_id: uuid::Uuid, root: &Path, recorded: Option<&SourceVolume>) {
        let Some(volume) = crate::source_volume(root) else {
            return;
        };
        if recorded == Some(&volume) {
            return;
        }
        if let Err(error) = self
            .writer
            .call_blocking(move |db| db.set_source_volume(source_id, Some(&volume)))
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()))
        {
            tracing::warn!(%error, "could not record the source volume");
        }
    }
}

impl JobHandler for ScanJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok((source_id, quick)) = scan_request_from_payload(&context.claim().payload_json)
        else {
            return JobOutcome::Failed("invalid source scan job".to_owned());
        };
        // Paused after the claim; the claim query skips it from now on.
        if let Ok(Ok(true)) = self
            .writer
            .call_blocking(move |db| db.source_indexing_paused(source_id))
        {
            return JobOutcome::Interrupted;
        }
        let source = match self.writer.call_blocking(move |db| db.source(source_id)) {
            Ok(Ok(Some(source))) => source,
            Ok(Ok(None)) => return JobOutcome::Completed,
            Ok(Err(_)) | Err(_) => {
                return JobOutcome::Retry("could not read the library source".to_owned());
            }
        };
        let Ok(root) = path_from_key(&source.path_key) else {
            return JobOutcome::Failed("path cannot be represented on this platform".to_owned());
        };
        // An unavailable root is reported by the scan itself as offline.
        let identity = NativeFileIdentityProvider::for_source_root(&root)
            .unwrap_or_else(|_| NativeFileIdentityProvider::untrusted());
        let mut repository = self.writer.clone();
        let outcome = reconcile_source(SourceScan {
            source_id,
            root: &root,
            repository: &mut repository,
            identity: &identity,
            classifier: &NativeEntryClassifier,
            codec: &NativePathCodec,
            cancel: context.cancel_flag(),
            now: self.clock.now(),
            quick,
        });
        match outcome {
            Ok(outcome) => {
                match outcome {
                    ReconcileOutcome::Completed {
                        counts, summary, ..
                    } => tracing::info!(
                        reused = counts.reused_hashes,
                        queued = counts.queued_hashes,
                        missing = summary.missing_locations,
                        orphaned = summary.orphaned_assets,
                        quick,
                        "source scan completed"
                    ),
                    // Nothing was marked missing; the next complete scan reconciles.
                    ReconcileOutcome::Incomplete { counts, .. } => tracing::warn!(
                        reused = counts.reused_hashes,
                        queued = counts.queued_hashes,
                        "source scan incomplete"
                    ),
                    ReconcileOutcome::Offline => tracing::info!("source offline"),
                }
                if !matches!(outcome, ReconcileOutcome::Offline) {
                    self.record_volume(source_id, &root, source.volume.as_ref());
                }
                self.waker.wake();
                JobOutcome::Completed
            }
            Err(ReconcileError::Cancelled) => JobOutcome::Interrupted,
            Err(ReconcileError::Repository(error)) => {
                // A newer scan of the same source superseded this one.
                if matches!(
                    error.downcast_ref::<WriterError>(),
                    Some(WriterError::Database(
                        DbError::StaleScan { .. } | DbError::UnknownSource
                    ))
                ) {
                    self.waker.wake();
                    return JobOutcome::Completed;
                }
                JobOutcome::Retry("could not record the scan".to_owned())
            }
        }
    }
}
