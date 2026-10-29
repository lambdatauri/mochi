//! The `full_file_hashing` job handler.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use mochi_core::{PathCodec, StorageMedium};
use mochi_db::{DatabaseWriter, DbError, SourceRecord, WriterError, hash_request_from_payload};
use mochi_indexer::{
    HashJobError, HashLimiter, HashOutcome, StreamingContentHasher, hash_location,
};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::{
    NativeFileIdentityProvider, NativePathCodec, path_from_key, storage_medium, volume_key,
};
use uuid::Uuid;

/// Hashes one location per job, bounded per physical volume by a shared
/// [`HashLimiter`]. Outcome messages are persisted, so they never name a path.
pub struct HashJobHandler {
    writer: DatabaseWriter,
    limiter: Arc<HashLimiter>,
    /// Filesystem trust is decided per source root and volume, because
    /// deciding it lists every mounted disk.
    identities: Mutex<HashMap<(Uuid, u64), NativeFileIdentityProvider>>,
    /// Detected once per volume for the same reason.
    media: Mutex<HashMap<u64, StorageMedium>>,
}

impl HashJobHandler {
    #[must_use]
    pub fn new(writer: DatabaseWriter, limiter: Arc<HashLimiter>) -> Self {
        Self {
            writer,
            limiter,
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
        match hash_location(
            &request,
            &root.join(relative),
            &mut repository,
            &StreamingContentHasher,
            &identity,
            &mut |_| {},
        ) {
            // A missing file is reconciled by the next complete scan.
            Ok(HashOutcome::Registered { .. } | HashOutcome::Missing) => JobOutcome::Completed,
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
