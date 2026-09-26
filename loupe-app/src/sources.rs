//! Adding and rescanning library sources.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use loupe_core::JobKind;
use loupe_db::{
    DatabaseWriter, DbError, RemovedSource, SourceAddition, SourceRemovalMode, WriterError,
};
use loupe_jobs::{Clock, JobWaker, RunnerControl};
use loupe_platform::{CaseSensitivity, display_path, path_from_key, path_key, roots_overlap};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum AddSourceError {
    #[error("the folder is unavailable: {0}")]
    Unavailable(#[source] io::Error),
    #[error("the path is not a folder")]
    NotADirectory,
    /// The MVP rejects nested roots so one file is never counted twice.
    #[error("the folder overlaps an existing library source")]
    Overlaps { existing: Uuid },
    #[error("the library database is unavailable: {0}")]
    Database(#[from] WriterError),
}

impl From<DbError> for AddSourceError {
    fn from(error: DbError) -> Self {
        Self::Database(WriterError::Database(error))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddedSource {
    pub id: Uuid,
    /// False when the same folder was already a source.
    pub created: bool,
    /// The reconciliation job scheduled for it.
    pub scan_job: Uuid,
}

/// Source management shared by the Tauri commands.
#[derive(Clone)]
pub struct SourceService {
    writer: DatabaseWriter,
    clock: Arc<dyn Clock>,
    waker: JobWaker,
}

impl SourceService {
    pub async fn remove_source(
        &self,
        id: Uuid,
        mode: SourceRemovalMode,
    ) -> Result<RemovedSource, WriterError> {
        self.writer
            .call(move |db| db.remove_source(id, mode))
            .await?
            .map_err(WriterError::Database)
    }
    #[must_use]
    pub fn new(writer: DatabaseWriter, clock: Arc<dyn Clock>, waker: JobWaker) -> Self {
        Self {
            writer,
            clock,
            waker,
        }
    }

    /// Register `root` as a source and schedule its first scan. Adding the same
    /// folder again schedules a rescan instead.
    pub async fn add_source(&self, root: &Path) -> Result<AddedSource, AddSourceError> {
        let canonical = canonical_root(root).await?;
        let key = path_key(&canonical);
        let display = display_path(&canonical);
        let case = CaseSensitivity::assumed_for_host();
        let addition = self
            .writer
            .call(move |db| {
                db.add_source_unless_overlapping(&key, &display, &|existing, proposed| {
                    match (path_from_key(existing), path_from_key(proposed)) {
                        (Ok(existing), Ok(proposed)) => roots_overlap(&existing, &proposed, case),
                        // A root this platform cannot decode might overlap; refuse.
                        _ => true,
                    }
                })
            })
            .await??;
        let (id, created) = match addition {
            SourceAddition::Added(id) => (id, true),
            SourceAddition::AlreadyPresent(id) => (id, false),
            SourceAddition::Overlaps(existing) => {
                return Err(AddSourceError::Overlaps { existing });
            }
        };
        let scan_job = self.rescan(id).await?;
        Ok(AddedSource {
            id,
            created,
            scan_job,
        })
    }

    /// Pause or resume scanning and hashing of one source. Pausing stops its
    /// running scan and hash jobs and returns them to the queue; other
    /// sources, previews, and analysis are unaffected.
    pub async fn set_indexing_paused(
        &self,
        source_id: Uuid,
        paused: bool,
        control: &RunnerControl,
    ) -> Result<(), WriterError> {
        self.writer
            .call(move |db| db.set_source_indexing_paused(source_id, paused))
            .await??;
        if paused {
            for kind in [JobKind::SourceReconciliation, JobKind::FullFileHashing] {
                control
                    .interrupt_matching(kind, |payload| payload_source(payload) == Some(source_id));
            }
        } else {
            self.waker.wake();
        }
        Ok(())
    }

    /// Schedule a reconciliation of `source_id`.
    pub async fn rescan(&self, source_id: Uuid) -> Result<Uuid, WriterError> {
        let now = self.clock.now();
        let job = self
            .writer
            .call(move |db| db.enqueue_source_scan(source_id, now))
            .await??;
        self.waker.wake();
        Ok(job)
    }
}

fn payload_source(payload_json: &str) -> Option<Uuid> {
    let payload: serde_json::Value = serde_json::from_str(payload_json).ok()?;
    Uuid::parse_str(payload.get("source_id")?.as_str()?).ok()
}

/// Resolve links and `..` so an overlap cannot hide behind another spelling.
async fn canonical_root(root: &Path) -> Result<PathBuf, AddSourceError> {
    let canonical = tokio::fs::canonicalize(root)
        .await
        .map_err(AddSourceError::Unavailable)?;
    let metadata = tokio::fs::metadata(&canonical)
        .await
        .map_err(AddSourceError::Unavailable)?;
    if !metadata.is_dir() {
        return Err(AddSourceError::NotADirectory);
    }
    Ok(canonical)
}
