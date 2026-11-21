//! Source reconciliation and the full-file hashing job.
//!
//! Reconciliation walks a source once per scan generation. A file whose
//! trustworthy fingerprint matches a verified hash is registered immediately;
//! every other file is stamped as seen and gets a persisted hashing job. Only a
//! complete, uncancelled walk finishes the generation and marks unseen
//! locations missing.

use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use mochi_core::{
    ContentHasher, EntryClassifier, FileIdentityProvider, FileLocatorFingerprint, HashRequest,
    HashedLocation, LocationRepository, PathCodec, ScanSummary,
};
use thiserror::Error;
use uuid::Uuid;

use crate::walk::{Discovery, WalkError, WalkReport, walk_source};

type BoxError = Box<dyn Error + Send + Sync>;

#[derive(Debug, Error)]
pub enum ReconcileError {
    #[error("scan was cancelled")]
    Cancelled,
    #[error("persistence failed: {0}")]
    Repository(#[source] BoxError),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReconcileCounts {
    /// Candidates registered from a verified hash without reading them.
    pub reused_hashes: u64,
    /// Candidates queued for a full hash.
    pub queued_hashes: u64,
    /// Candidates whose fingerprint could not be read; queued for hashing.
    pub unreadable_fingerprints: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReconcileOutcome {
    /// The walk saw everything; unseen locations were marked missing.
    Completed {
        walk: WalkReport,
        counts: ReconcileCounts,
        summary: ScanSummary,
    },
    /// Part of the source was unreadable, so nothing was marked missing.
    Incomplete {
        walk: WalkReport,
        counts: ReconcileCounts,
    },
    /// The root was unavailable; its locations are now offline.
    Offline,
}

/// Collaborators for one source scan.
pub struct SourceScan<'a, R, I, C, P>
where
    R: LocationRepository,
    I: FileIdentityProvider + ?Sized,
    C: EntryClassifier + ?Sized,
    P: PathCodec + ?Sized,
{
    pub source_id: Uuid,
    pub root: &'a Path,
    pub repository: &'a mut R,
    pub identity: &'a I,
    pub classifier: &'a C,
    pub codec: &'a P,
    pub cancel: &'a AtomicBool,
    /// Queue time for hashing jobs, in the job queue's clock.
    pub now: i64,
    /// Quick rescan: on any disk, reuse the hash already recorded at the
    /// same relative path while size and modification time match, instead
    /// of only where file IDs are untrusted (ADR 0036).
    pub quick: bool,
}

pub fn reconcile_source<R, I, C, P>(
    scan: SourceScan<'_, R, I, C, P>,
) -> Result<ReconcileOutcome, ReconcileError>
where
    R: LocationRepository,
    I: FileIdentityProvider + ?Sized,
    C: EntryClassifier + ?Sized,
    P: PathCodec + ?Sized,
{
    let SourceScan {
        source_id,
        root,
        repository,
        identity,
        classifier,
        codec,
        cancel,
        now,
        quick,
    } = scan;
    if !root.is_dir() {
        repository
            .mark_source_offline(source_id)
            .map_err(repository_error)?;
        return Ok(ReconcileOutcome::Offline);
    }
    let generation = repository
        .begin_source_scan(source_id)
        .map_err(repository_error)?;
    let mut counts = ReconcileCounts::default();

    let walk = walk_source(root, classifier, cancel, &mut |discovery| {
        let (file, placeholder) = match discovery {
            Discovery::Candidate(file) => (file, false),
            Discovery::Placeholder(file) => (file, true),
        };
        let relative_path = codec.encode(&file.relative_path);
        if placeholder {
            // Keep an evicted, previously indexed file retained without reading it.
            repository
                .touch_location(source_id, &relative_path, generation)
                .map_err(repository_error)?;
            return Ok(());
        }
        let display_path = file.relative_path.to_string_lossy().into_owned();
        let fingerprint = match identity.fingerprint(&file.absolute_path) {
            Ok(fingerprint) => Some(fingerprint),
            Err(_) => {
                counts.unreadable_fingerprints += 1;
                None
            }
        };
        if let Some(fingerprint) = &fingerprint {
            let mut reusable = if fingerprint.identity.is_some() {
                repository
                    .reusable_hash(fingerprint)
                    .map_err(repository_error)?
            } else {
                None
            };
            if reusable.is_none()
                && (quick || (fingerprint.identity.is_none() && fingerprint.reuse_by_path))
            {
                // A quick rescan trusts path, size, and modification time
                // even where file IDs would otherwise decide.
                let by_path = FileLocatorFingerprint {
                    reuse_by_path: fingerprint.reuse_by_path || quick,
                    ..fingerprint.clone()
                };
                reusable = repository
                    .reusable_hash_at_path(source_id, &relative_path, &by_path)
                    .map_err(repository_error)?;
            }
            if let Some(hash) = reusable {
                repository
                    .register_hashed_location(&HashedLocation {
                        source_id,
                        relative_path: &relative_path,
                        display_path: &display_path,
                        hash,
                        fingerprint,
                        generation,
                    })
                    .map_err(repository_error)?;
                counts.reused_hashes += 1;
                return Ok(());
            }
        }
        repository
            .touch_location(source_id, &relative_path, generation)
            .map_err(repository_error)?;
        repository
            .enqueue_hash(
                &HashRequest {
                    source_id,
                    relative_path,
                    display_path,
                    generation,
                    byte_length: Some(file.byte_length),
                },
                now,
            )
            .map_err(repository_error)?;
        counts.queued_hashes += 1;
        Ok(())
    });

    let walk = match walk {
        Ok(walk) => walk,
        Err(WalkError::Cancelled) => return Err(ReconcileError::Cancelled),
        Err(WalkError::Visit(error)) => return Err(error),
        // The root vanished between the availability check and the walk.
        Err(WalkError::RootUnavailable(_)) => {
            repository
                .mark_source_offline(source_id)
                .map_err(repository_error)?;
            return Ok(ReconcileOutcome::Offline);
        }
    };
    if !walk.is_complete() {
        return Ok(ReconcileOutcome::Incomplete { walk, counts });
    }
    let summary = repository
        .finish_source_scan(source_id, generation)
        .map_err(repository_error)?;
    Ok(ReconcileOutcome::Completed {
        walk,
        counts,
        summary,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HashOutcome {
    Registered {
        asset_id: Uuid,
    },
    /// The file changed while it was read; retry the job later.
    Changed,
    /// The file no longer exists; the next scan reconciles it.
    Missing,
}

#[derive(Debug, Error)]
pub enum HashJobError {
    #[error("could not read the file: {0}")]
    Io(#[source] io::Error),
    #[error("hashing failed: {0}")]
    Hash(#[source] BoxError),
    #[error("persistence failed: {0}")]
    Repository(#[source] BoxError),
}

/// Execute one `full_file_hashing` job for the file at `absolute_path`.
/// The caller holds a [`crate::WorkPermit`] for the file's volume.
pub fn hash_location<R, H, I>(
    request: &HashRequest,
    absolute_path: &Path,
    repository: &mut R,
    hasher: &H,
    identity: &I,
    progress: &mut dyn FnMut(u64),
) -> Result<HashOutcome, HashJobError>
where
    R: LocationRepository,
    H: ContentHasher<Error = crate::HashError> + ?Sized,
    I: FileIdentityProvider<Error = io::Error> + ?Sized,
{
    let before = match identity.fingerprint(absolute_path) {
        Ok(fingerprint) => fingerprint,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashOutcome::Missing),
        Err(error) => return Err(HashJobError::Io(error)),
    };
    let hash = match hasher.hash_path(absolute_path, progress) {
        Ok(hash) => hash,
        Err(crate::HashError::ChangedDuringHash) => return Ok(HashOutcome::Changed),
        Err(crate::HashError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(HashOutcome::Missing);
        }
        Err(error) => return Err(HashJobError::Hash(Box::new(error))),
    };
    // The hasher checks size and time; identity catches a same-size,
    // same-time replacement between the fingerprint and the read.
    match identity.fingerprint(absolute_path) {
        Ok(after) if after == before && after.byte_length == hash.byte_length => {}
        Ok(_) => return Ok(HashOutcome::Changed),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashOutcome::Missing),
        Err(error) => return Err(HashJobError::Io(error)),
    }
    let asset_id = repository
        .register_hashed_location(&HashedLocation {
            source_id: request.source_id,
            relative_path: &request.relative_path,
            display_path: &request.display_path,
            hash,
            fingerprint: &before,
            generation: request.generation,
        })
        .map_err(|error| HashJobError::Repository(Box::new(error)))?;
    Ok(HashOutcome::Registered { asset_id })
}

fn repository_error(error: impl Error + Send + Sync + 'static) -> ReconcileError {
    ReconcileError::Repository(Box::new(error))
}
