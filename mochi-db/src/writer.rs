//! The serialized writer actor (implementation plan §3.1).
//!
//! One thread owns the write connection and runs commands in arrival order.
//! Asynchronous callers await a reply; blocking callers (for example hashing
//! handlers on a blocking thread pool) wait on it directly. The bounded channel
//! applies backpressure instead of queueing unbounded work in memory.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mochi_core::{
    ContentHash, FileLocatorFingerprint, HashRequest, HashedLocation, JobClaim, JobKind,
    JobRepository, LocationRepository, PathKey, ScanSummary,
};
use thiserror::Error;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::{Database, DbError};

const COMMAND_CAPACITY: usize = 256;

/// Minimum time between the writer's own WAL truncations.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);

type Command = Box<dyn FnOnce(&mut Database) + Send>;

#[derive(Debug, Error)]
pub enum WriterError {
    #[error("the database writer has stopped")]
    Stopped,
    #[error(transparent)]
    Database(#[from] DbError),
}

/// Counts writer commands that changed rows, so readers can tell when their
/// projections of the database may be out of date. It is bumped before the
/// caller is answered, so a caller that saw its write finish also sees the
/// new generation. Commands that change nothing, such as reads and claims
/// that find no job, leave it alone; otherwise idle polling would keep every
/// projection stale. A panicking command rolls back and is not counted.
#[derive(Clone, Debug, Default)]
pub struct WriteGeneration(Arc<AtomicU64>);

impl WriteGeneration {
    pub fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn bump(&self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// Cloneable handle to the writer thread.
#[derive(Clone, Debug)]
pub struct DatabaseWriter {
    sender: mpsc::Sender<Command>,
    generation: WriteGeneration,
}

/// Joins the writer thread once every handle is dropped.
#[derive(Debug)]
pub struct WriterThread(JoinHandle<()>);

impl WriterThread {
    /// Wait for queued commands to finish after the last handle is dropped.
    pub fn join(self) {
        // Command panics are caught, so the thread itself cannot panic.
        let _ = self.0.join();
    }
}

impl DatabaseWriter {
    pub fn spawn(database: Database) -> io::Result<(Self, WriterThread)> {
        Self::spawn_with(database, CHECKPOINT_INTERVAL)
    }

    /// Like `spawn`, truncating the WAL at most once per `checkpoint_interval`.
    ///
    /// Readers that overlap continuously stop SQLite from restarting the WAL,
    /// so it grows without bound. Whenever the queue drains and
    /// the interval has passed, the writer runs a `TRUNCATE` checkpoint that
    /// waits briefly for readers.
    fn spawn_with(
        mut database: Database,
        checkpoint_interval: Duration,
    ) -> io::Result<(Self, WriterThread)> {
        let (sender, mut receiver) = mpsc::channel::<Command>(COMMAND_CAPACITY);
        let generation = WriteGeneration::default();
        let thread = thread::Builder::new()
            .name("mochi-db-writer".to_owned())
            .spawn(move || {
                let mut last_checkpoint = Instant::now();
                loop {
                    let command = match receiver.try_recv() {
                        Ok(command) => command,
                        Err(TryRecvError::Disconnected) => break,
                        Err(TryRecvError::Empty) => {
                            if last_checkpoint.elapsed() >= checkpoint_interval {
                                database.truncate_wal();
                                last_checkpoint = Instant::now();
                            }
                            match receiver.blocking_recv() {
                                Some(command) => command,
                                None => break,
                            }
                        }
                    };
                    // A panicking command drops its reply, which its caller sees
                    // as `Stopped`; an open transaction rolls back on unwind.
                    let _ = catch_unwind(AssertUnwindSafe(|| command(&mut database)));
                }
            })?;
        Ok((Self { sender, generation }, WriterThread(thread)))
    }

    /// The generation bumped after every command that changed rows.
    pub fn generation(&self) -> WriteGeneration {
        self.generation.clone()
    }

    /// Run `command` on the writer thread.
    pub async fn call<R, F>(&self, command: F) -> Result<R, WriterError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Database) -> R + Send + 'static,
    {
        let (reply, response) = oneshot::channel();
        let generation = self.generation.clone();
        self.sender
            .send(Box::new(move |database| {
                let before = database.total_changes();
                let result = command(database);
                if database.total_changes() != before {
                    generation.bump();
                }
                let _ = reply.send(result);
            }))
            .await
            .map_err(|_| WriterError::Stopped)?;
        response.await.map_err(|_| WriterError::Stopped)
    }

    /// Run `command` from a thread outside the async runtime.
    ///
    /// # Panics
    ///
    /// Panics when called from within an asynchronous execution context.
    pub fn call_blocking<R, F>(&self, command: F) -> Result<R, WriterError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Database) -> R + Send + 'static,
    {
        let (reply, response) = oneshot::channel();
        let generation = self.generation.clone();
        self.sender
            .blocking_send(Box::new(move |database| {
                let before = database.total_changes();
                let result = command(database);
                if database.total_changes() != before {
                    generation.bump();
                }
                let _ = reply.send(result);
            }))
            .map_err(|_| WriterError::Stopped)?;
        response.blocking_recv().map_err(|_| WriterError::Stopped)
    }

    async fn try_call<R, F>(&self, command: F) -> Result<R, WriterError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Database) -> Result<R, DbError> + Send + 'static,
    {
        Ok(self.call(command).await??)
    }

    fn try_call_blocking<R, F>(&self, command: F) -> Result<R, WriterError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Database) -> Result<R, DbError> + Send + 'static,
    {
        Ok(self.call_blocking(command)??)
    }
}

impl JobRepository for DatabaseWriter {
    type Error = WriterError;

    async fn claim_job_of_kind(
        &self,
        kind: JobKind,
        now: i64,
        lease_seconds: i64,
    ) -> Result<Option<JobClaim>, WriterError> {
        self.try_call(move |db| db.claim_job_of_kind(kind, now, lease_seconds))
            .await
    }

    async fn renew_lease(
        &self,
        claim: JobClaim,
        now: i64,
        lease_seconds: i64,
    ) -> Result<bool, WriterError> {
        self.try_call(move |db| db.renew_lease(&claim, now, lease_seconds))
            .await
    }

    async fn complete_job(&self, claim: JobClaim, now: i64) -> Result<bool, WriterError> {
        self.try_call(move |db| db.complete_job(&claim, now)).await
    }

    async fn fail_job(
        &self,
        claim: JobClaim,
        now: i64,
        retryable: bool,
        error: String,
    ) -> Result<bool, WriterError> {
        self.try_call(move |db| db.fail_job(&claim, now, retryable, &error))
            .await
    }

    async fn release_job(&self, claim: JobClaim, now: i64) -> Result<bool, WriterError> {
        self.try_call(move |db| db.release_job(&claim, now)).await
    }

    async fn recover_expired_leases(&self, now: i64) -> Result<usize, WriterError> {
        self.try_call(move |db| db.recover_expired_leases(now))
            .await
    }
}

/// Blocking adapter for reconciliation and hashing running off the runtime.
impl LocationRepository for DatabaseWriter {
    type Error = WriterError;

    fn begin_source_scan(&mut self, source_id: Uuid) -> Result<u64, WriterError> {
        self.try_call_blocking(move |db| db.begin_source_scan(source_id))
    }

    fn reusable_hash(
        &self,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, WriterError> {
        let fingerprint = fingerprint.clone();
        self.try_call_blocking(move |db| db.reusable_hash(&fingerprint))
    }

    fn reusable_hash_at_path(
        &self,
        source_id: Uuid,
        relative_path: &PathKey,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, WriterError> {
        let relative_path = relative_path.clone();
        let fingerprint = fingerprint.clone();
        self.try_call_blocking(move |db| {
            db.reusable_hash_at_path(source_id, &relative_path, &fingerprint)
        })
    }

    fn register_hashed_location(
        &mut self,
        location: &HashedLocation<'_>,
    ) -> Result<Uuid, WriterError> {
        let source_id = location.source_id;
        let relative_path = location.relative_path.clone();
        let display_path = location.display_path.to_owned();
        let hash = location.hash;
        let fingerprint = location.fingerprint.clone();
        let generation = location.generation;
        self.try_call_blocking(move |db| {
            db.register_hashed_location(&HashedLocation {
                source_id,
                relative_path: &relative_path,
                display_path: &display_path,
                hash,
                fingerprint: &fingerprint,
                generation,
            })
        })
    }

    fn touch_location(
        &mut self,
        source_id: Uuid,
        relative_path: &PathKey,
        generation: u64,
    ) -> Result<bool, WriterError> {
        let relative_path = relative_path.clone();
        self.try_call_blocking(move |db| db.touch_location(source_id, &relative_path, generation))
    }

    fn enqueue_hash(&mut self, request: &HashRequest, now: i64) -> Result<Uuid, WriterError> {
        let request = request.clone();
        self.try_call_blocking(move |db| LocationRepository::enqueue_hash(db, &request, now))
    }

    fn finish_source_scan(
        &mut self,
        source_id: Uuid,
        generation: u64,
    ) -> Result<ScanSummary, WriterError> {
        self.try_call_blocking(move |db| db.finish_source_scan(source_id, generation))
    }

    fn mark_source_offline(&mut self, source_id: Uuid) -> Result<(), WriterError> {
        self.try_call_blocking(move |db| db.mark_source_offline(source_id))
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::{JobKind, JobRepository, JobState};

    use super::{DatabaseWriter, WriterError};
    use crate::Database;

    fn writer() -> (DatabaseWriter, super::WriterThread) {
        DatabaseWriter::spawn(Database::open_in_memory_for_tests()).unwrap()
    }

    #[test]
    fn idle_writer_truncates_a_wal_that_readers_kept_growing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let database = Database::open(&path).unwrap();
        let (writer, thread) =
            DatabaseWriter::spawn_with(database, std::time::Duration::ZERO).unwrap();
        let reader = rusqlite::Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM content_assets;")
            .unwrap();
        for n in 0..50 {
            writer
                .call_blocking(move |db| {
                    db.connection.execute(
                        "INSERT OR REPLACE INTO settings(key, value) VALUES ('wal-test', ?1)",
                        [n.to_string()],
                    )
                })
                .unwrap()
                .unwrap();
        }
        let wal = directory.path().join("library.sqlite-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        reader.execute_batch("COMMIT").unwrap();
        drop(reader);
        writer.call_blocking(|_| ()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::fs::metadata(&wal).unwrap().len() > 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "WAL was not truncated"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(writer);
        thread.join();
    }

    #[test]
    fn only_commands_that_change_rows_bump_the_write_generation() {
        let (writer, thread) = writer();
        let generation = writer.generation();
        let before = generation.current();
        writer.call_blocking(|_| ()).unwrap();
        assert!(
            writer
                .call_blocking(|db| db.claim_job(0, 10))
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert_eq!(generation.current(), before);
        writer
            .call_blocking(|db| db.enqueue_job(JobKind::FullFileHashing, "hash:a", "{}", 0))
            .unwrap()
            .unwrap();
        assert_eq!(generation.current(), before + 1);
        let panicked = writer.call_blocking(|db| -> () {
            db.enqueue_job(JobKind::FullFileHashing, "hash:b", "{}", 0)
                .unwrap();
            panic!("boom")
        });
        assert!(matches!(panicked, Err(WriterError::Stopped)));
        assert_eq!(generation.current(), before + 1);
        drop(writer);
        thread.join();
    }

    #[tokio::test]
    async fn async_and_blocking_callers_share_one_serialized_connection() {
        let (writer, thread) = writer();
        let id = writer
            .call(|db| db.enqueue_job(JobKind::FullFileHashing, "hash:a", "{}", 0))
            .await
            .unwrap()
            .unwrap();
        let blocking = writer.clone();
        let claim = tokio::task::spawn_blocking(move || {
            blocking
                .call_blocking(|db| db.claim_job(0, 10))
                .unwrap()
                .unwrap()
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(claim.id, id);
        assert!(writer.complete_job(claim, 1).await.unwrap());
        let state = writer.call(move |db| db.job_state(id)).await.unwrap();
        assert_eq!(state.unwrap(), Some(JobState::Completed));
        drop(writer);
        thread.join();
    }

    #[tokio::test]
    async fn a_panicking_command_does_not_stop_the_writer() {
        let (writer, _thread) = writer();
        let result = writer.call(|_db| -> () { panic!("command failed") }).await;
        assert!(matches!(result, Err(WriterError::Stopped)));
        assert!(writer.call(|db| db.counts()).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn concurrent_claims_never_hand_out_the_same_job() {
        let (writer, _thread) = writer();
        for index in 0..20 {
            writer
                .call(move |db| {
                    db.enqueue_job(JobKind::PreviewGeneration, &format!("p:{index}"), "{}", 0)
                })
                .await
                .unwrap()
                .unwrap();
        }
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let writer = writer.clone();
            tasks.push(tokio::spawn(async move {
                let mut claimed = Vec::new();
                while let Some(claim) = writer
                    .claim_job_of_kind(JobKind::PreviewGeneration, 0, 60)
                    .await
                    .unwrap()
                {
                    claimed.push(claim.id);
                }
                claimed
            }));
        }
        let mut all = Vec::new();
        for task in tasks {
            all.extend(task.await.unwrap());
        }
        let unique: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!((all.len(), unique.len()), (20, 20));
    }
}
