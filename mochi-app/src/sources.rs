//! Adding and rescanning library sources.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mochi_core::JobKind;
use mochi_core::PathKey;
use mochi_db::{
    DatabaseWriter, DbError, RemovedSource, SampledLocation, SourceAddition, SourceRelocation,
    SourceRemovalMode, SourceVolume, WriterError,
};
use mochi_jobs::{Clock, JobWaker, RunnerControl};
use mochi_platform::{
    CaseSensitivity, display_path, path_from_key, path_key, roots_overlap, volume_of,
};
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

#[derive(Debug, Error)]
pub enum RelocateSourceError {
    #[error("the folder is unavailable: {0}")]
    Unavailable(#[source] io::Error),
    #[error("the path is not a folder")]
    NotADirectory,
    #[error("the folder overlaps another library source")]
    Overlaps { existing: Uuid },
    /// None of the sampled files is in the folder; relocating needs `force`.
    #[error("the folder holds none of the {sampled} sampled files")]
    NoMatchingFiles { sampled: u32 },
    #[error("the library database is unavailable: {0}")]
    Database(#[from] WriterError),
}

impl From<DbError> for RelocateSourceError {
    fn from(error: DbError) -> Self {
        Self::Database(WriterError::Database(error))
    }
}

impl From<AddSourceError> for RelocateSourceError {
    fn from(error: AddSourceError) -> Self {
        match error {
            AddSourceError::Unavailable(error) => Self::Unavailable(error),
            AddSourceError::NotADirectory => Self::NotADirectory,
            AddSourceError::Overlaps { existing } => Self::Overlaps { existing },
            AddSourceError::Database(error) => Self::Database(error),
        }
    }
}

/// How many of a source's files a folder was checked against.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FolderMatch {
    pub matched: u32,
    pub sampled: u32,
}

impl FolderMatch {
    /// Files checked before a folder is accepted as a source's new root.
    pub const SAMPLE: u32 = 20;

    /// At least four in five sampled files are present; an empty source
    /// matches any folder.
    #[must_use]
    pub const fn is_convincing(self) -> bool {
        self.matched * 5 >= self.sampled * 4
    }
}

/// Count the sampled files present in `root` with their recorded length.
#[must_use]
pub fn match_folder(root: &Path, samples: &[SampledLocation]) -> FolderMatch {
    let matched = samples
        .iter()
        .filter(|sample| {
            path_from_key(&sample.relative_path).is_ok_and(|relative| {
                std::fs::metadata(root.join(relative)).is_ok_and(|metadata| {
                    metadata.is_file() && metadata.len() == sample.byte_length
                })
            })
        })
        .count();
    FolderMatch {
        matched: u32::try_from(matched).unwrap_or(u32::MAX),
        sampled: u32::try_from(samples.len()).unwrap_or(u32::MAX),
    }
}

/// The volume holding `root`, as recorded on its source.
#[must_use]
pub fn source_volume(root: &Path) -> Option<SourceVolume> {
    let (volume, relative) = volume_of(root).ok().flatten()?;
    Some(SourceVolume {
        id: volume.id,
        label: volume.label,
        relative_key: path_key(&relative),
    })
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
                    keys_overlap(existing, proposed, case)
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

    /// Point `source_id` at `root`, for a folder whose disk returned under
    /// another drive letter or that was moved, and rescan it there. Every
    /// record of the source is kept. Unless `force` is set, a folder holding
    /// none of a sample of the source's files is refused.
    pub async fn relocate(
        &self,
        source_id: Uuid,
        root: &Path,
        force: bool,
    ) -> Result<FolderMatch, RelocateSourceError> {
        let canonical = canonical_root(root).await?;
        let samples = self
            .writer
            .call(move |db| db.sample_locations(source_id, FolderMatch::SAMPLE))
            .await??;
        let checked = canonical.clone();
        let (found, volume) = tokio::task::spawn_blocking(move || {
            (match_folder(&checked, &samples), source_volume(&checked))
        })
        .await
        .map_err(|error| RelocateSourceError::Unavailable(io::Error::other(error)))?;
        if !force && found.sampled > 0 && found.matched == 0 {
            return Err(RelocateSourceError::NoMatchingFiles {
                sampled: found.sampled,
            });
        }
        let key = path_key(&canonical);
        let display = display_path(&canonical);
        let case = CaseSensitivity::assumed_for_host();
        let relocation = self
            .writer
            .call(move |db| {
                db.relocate_source(source_id, &key, &display, &|existing, proposed| {
                    keys_overlap(existing, proposed, case)
                })
            })
            .await??;
        if let SourceRelocation::Overlaps(existing) = relocation {
            return Err(RelocateSourceError::Overlaps { existing });
        }
        if let Some(volume) = volume {
            self.writer
                .call(move |db| db.set_source_volume(source_id, Some(&volume)))
                .await??;
        }
        tracing::info!(%source_id, matched = found.matched, sampled = found.sampled, "source relocated");
        // Locations are kept relative to the root, so unchanged files are
        // found by path, size, and time even where file IDs differ now.
        self.quick_rescan(source_id).await?;
        Ok(found)
    }

    /// Schedule a quick reconciliation of `source_id`, which reuses a
    /// recorded hash whenever path, size, and modification time match
    /// (ADR 0036).
    pub async fn quick_rescan(&self, source_id: Uuid) -> Result<Uuid, WriterError> {
        let now = self.clock.now();
        let job = self
            .writer
            .call(move |db| db.enqueue_quick_source_scan(source_id, now))
            .await??;
        self.waker.wake();
        Ok(job)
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

fn keys_overlap(existing: &PathKey, proposed: &PathKey, case: CaseSensitivity) -> bool {
    match (path_from_key(existing), path_from_key(proposed)) {
        (Ok(existing), Ok(proposed)) => roots_overlap(&existing, &proposed, case),
        // A root this platform cannot decode might overlap; refuse.
        _ => true,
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
