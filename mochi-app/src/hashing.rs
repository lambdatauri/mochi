//! The `full_file_hashing` job handler.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mochi_core::{PathCodec, StorageMedium};
use mochi_db::{DatabaseWriter, DbError, SourceRecord, WriterError, hash_request_from_payload};
use mochi_indexer::{
    HashJobError, HashLimiter, HashLimits, HashOutcome, HashThroughput, StreamingContentHasher,
    hash_location, host_parallelism,
};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::{
    NativeFileIdentityProvider, NativePathCodec, path_from_key, storage_medium, volume_key,
};
use uuid::Uuid;

/// Limits for the streams chosen in Settings, or sized for this computer when
/// none were chosen. A stored choice above this computer's maximum, such as
/// one carried over from a larger machine, is lowered to it.
#[must_use]
pub fn hash_limits(streams: Option<u32>) -> HashLimits {
    match streams {
        None => HashLimits::default(),
        Some(streams) => HashLimits::with_streams(
            usize::try_from(streams)
                .unwrap_or(usize::MAX)
                .clamp(1, HashLimits::max_streams(host_parallelism())),
        ),
    }
}

/// Hashes one location per job, bounded per physical volume by a shared
/// [`HashLimiter`]. Outcome messages are persisted, so they never name a path.
pub struct HashJobHandler {
    writer: DatabaseWriter,
    limiter: Arc<HashLimiter>,
    throughput: Arc<HashThroughput>,
    /// Filesystem trust is decided per source root and volume, because
    /// deciding it lists every mounted disk.
    identities: Mutex<HashMap<(Uuid, u64), NativeFileIdentityProvider>>,
    /// Detected once per volume for the same reason.
    media: Mutex<HashMap<u64, StorageMedium>>,
}

impl HashJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        limiter: Arc<HashLimiter>,
        throughput: Arc<HashThroughput>,
    ) -> Self {
        Self {
            writer,
            limiter,
            throughput,
            identities: Mutex::new(HashMap::new()),
            media: Mutex::new(HashMap::new()),
        }
    }

    fn medium(&self, volume: u64, root: &Path) -> StorageMedium {
        let mut media = self.media.lock().unwrap_or_else(PoisonError::into_inner);
        *media
            .entry(volume)
            .or_insert_with(|| storage_medium(root).unwrap_or_default())
    }

    fn identity(&self, source: Uuid, volume: u64, root: &Path) -> NativeFileIdentityProvider {
        let mut identities = self
            .identities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        identities
            .entry((source, volume))
            .or_insert_with(|| {
                NativeFileIdentityProvider::for_source_root(root)
                    .unwrap_or_else(|_| NativeFileIdentityProvider::untrusted())
            })
            .clone()
    }

    fn source(&self, id: Uuid) -> Result<Option<SourceRecord>, JobOutcome> {
        match self.writer.call_blocking(move |db| db.source(id)) {
            Ok(Ok(source)) => Ok(source),
            Ok(Err(_)) | Err(_) => Err(JobOutcome::Retry(
                "could not read the library source".to_owned(),
            )),
        }
    }
}

impl JobHandler for HashJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(request) = hash_request_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid hashing job".to_owned());
        };
        let source_id = request.source_id;
        // Paused after the claim; the claim query skips it from now on.
        if let Ok(Ok(true)) = self
            .writer
            .call_blocking(move |db| db.source_indexing_paused(source_id))
        {
            return JobOutcome::Interrupted;
        }
        let source = match self.source(request.source_id) {
            Ok(Some(source)) => source,
            // The source was removed; its locations went with it.
            Ok(None) => return JobOutcome::Completed,
            Err(outcome) => return outcome,
        };
        let (Ok(root), Ok(relative)) = (
            path_from_key(&source.path_key),
            NativePathCodec.decode(&request.relative_path),
        ) else {
            return JobOutcome::Failed("path cannot be represented on this platform".to_owned());
        };
        let volume = match volume_key(&root) {
            Ok(volume) => volume,
            // The next scan marks an unavailable source offline.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return JobOutcome::Completed;
            }
            Err(_) => return JobOutcome::Retry("the source is unavailable".to_owned()),
        };
        let medium = self.medium(volume, &root);
        let Some(_permit) = self.limiter.acquire(volume, medium, context.cancel_flag()) else {
            return JobOutcome::Interrupted;
        };
        if context.is_cancelled() {
            return JobOutcome::Interrupted;
        }
        let identity = self.identity(source.id, volume, &root);
        let mut repository = self.writer.clone();
        let mut counted = 0;
        let mut progress = |bytes_read: u64| {
            self.throughput.record_bytes(
                source_id,
                Instant::now(),
                bytes_read.saturating_sub(counted),
            );
            counted = bytes_read;
        };
        match hash_location(
            &request,
            &root.join(relative),
            &mut repository,
            &StreamingContentHasher,
            &identity,
            &mut progress,
        ) {
            Ok(HashOutcome::Registered { .. }) => {
                self.throughput.record_file(source_id, Instant::now());
                JobOutcome::Completed
            }
            // A missing file is reconciled by the next complete scan.
            Ok(HashOutcome::Missing) => JobOutcome::Completed,
            Ok(HashOutcome::Changed) => {
                JobOutcome::Retry("the file changed while hashing".to_owned())
            }
            Err(HashJobError::Io(_)) => JobOutcome::Retry("could not read the file".to_owned()),
            Err(HashJobError::Hash(_)) => JobOutcome::Retry("hashing failed".to_owned()),
            Err(HashJobError::Repository(error)) => {
                if matches!(
                    error.downcast_ref::<WriterError>(),
                    Some(WriterError::Database(DbError::UnknownSource))
                ) {
                    JobOutcome::Completed
                } else {
                    JobOutcome::Retry("could not record the hash".to_owned())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mochi_indexer::{HashLimits, host_parallelism};

    use super::hash_limits;

    #[test]
    fn stored_streams_are_kept_within_this_computer() {
        let max = HashLimits::max_streams(host_parallelism());
        assert_eq!(hash_limits(None), HashLimits::default());
        assert_eq!(hash_limits(Some(1)), HashLimits::with_streams(1));
        assert_eq!(hash_limits(Some(0)), HashLimits::with_streams(1));
        assert_eq!(hash_limits(Some(u32::MAX)), HashLimits::with_streams(max));
    }
}
