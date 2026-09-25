//! Small bounded pool of read-only connections (implementation plan §3.1).
//!
//! Readers use their own connections to the WAL database, so they never queue
//! behind the serialized writer and only observe committed transactions. The
//! pool never migrates or writes: connections are opened read-only with
//! `query_only` set, and a database this build has not fully migrated is
//! refused. Callers on an async runtime acquire and query from a blocking task.

use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};

use crate::browse::{self, AssetCursor, AssetPage};
use crate::search::{self, SearchAssetPage};
use crate::{DbError, SCHEMA_VERSION};

/// Upper bound on open read connections for one pool.
pub const MAX_READ_CONNECTIONS: usize = 8;

#[derive(Clone, Debug)]
pub struct ReadPoolOptions {
    /// Connections opened at most, in `1..=MAX_READ_CONNECTIONS`.
    pub max_connections: usize,
    /// How long `get` waits for a connection when all are checked out.
    pub acquire_timeout: Duration,
    pub busy_timeout: Duration,
}

impl Default for ReadPoolOptions {
    fn default() -> Self {
        Self {
            max_connections: 4,
            acquire_timeout: Duration::from_secs(5),
            busy_timeout: Duration::from_secs(5),
        }
    }
}

/// Cloneable handle; clones share the same connections and bound.
#[derive(Clone)]
pub struct ReadPool {
    shared: Arc<Shared>,
}

struct Shared {
    path: PathBuf,
    options: ReadPoolOptions,
    state: Mutex<PoolState>,
    returned: Condvar,
}

struct PoolState {
    idle: Vec<Connection>,
    /// Idle plus checked-out connections, including one being opened.
    open: usize,
}

impl fmt::Debug for ReadPool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadPool")
            .field("max_connections", &self.shared.options.max_connections)
            .finish_non_exhaustive()
    }
}

impl ReadPool {
    /// Open a pool over a database the writer has already opened and migrated.
    /// One connection is opened eagerly to validate the database.
    pub fn open(path: &Path, options: ReadPoolOptions) -> Result<Self, DbError> {
        if !(1..=MAX_READ_CONNECTIONS).contains(&options.max_connections) {
            return Err(DbError::InvalidReadPoolSize(options.max_connections));
        }
        let pool = Self {
            shared: Arc::new(Shared {
                path: path.to_owned(),
                options,
                state: Mutex::new(PoolState {
                    idle: Vec::new(),
                    open: 0,
                }),
                returned: Condvar::new(),
            }),
        };
        drop(pool.get()?);
        Ok(pool)
    }

    /// Check out a connection, opening one while below the bound and otherwise
    /// waiting up to the acquire timeout for another reader to return one.
    pub fn get(&self) -> Result<PooledReader, DbError> {
        let shared = &self.shared;
        let started = Instant::now();
        let mut state = lock(&shared.state);
        loop {
            if let Some(connection) = state.idle.pop() {
                return Ok(self.reader(connection));
            }
            if state.open < shared.options.max_connections {
                // Reserve the slot, then open without holding the lock.
                state.open += 1;
                drop(state);
                return match shared.connect() {
                    Ok(connection) => Ok(self.reader(connection)),
                    Err(error) => {
                        lock(&shared.state).open -= 1;
                        shared.returned.notify_one();
                        Err(error)
                    }
                };
            }
            let remaining = shared
                .options
                .acquire_timeout
                .saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(DbError::ReadPoolTimeout);
            }
            state = shared
                .returned
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn reader(&self, connection: Connection) -> PooledReader {
        PooledReader {
            connection: Some(connection),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Shared {
    fn connect(&self) -> Result<Connection, DbError> {
        let connection = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(self.options.busy_timeout)?;
        connection.execute_batch("PRAGMA query_only = ON")?;
        let journal_mode: String =
            connection.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(DbError::NotWal);
        }
        // SQLite resolves every table when preparing a statement, so the
        // migrations table must be checked before it is queried.
        let migrated: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master \
             WHERE type = 'table' AND name = 'schema_migrations')",
            [],
            |row| row.get(0),
        )?;
        let version: i64 = if migrated {
            connection.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )?
        } else {
            0
        };
        if version > SCHEMA_VERSION {
            return Err(DbError::UnsupportedSchema(version));
        }
        if version < SCHEMA_VERSION {
            return Err(DbError::SchemaNotMigrated(version));
        }
        Ok(connection)
    }
}

/// A checked-out read-only connection, returned to the pool on drop.
pub struct PooledReader {
    connection: Option<Connection>,
    shared: Arc<Shared>,
}

impl PooledReader {
    /// One keyset page of the library; see `AssetPage`.
    pub fn browse_assets(
        &self,
        after: Option<&AssetCursor>,
        limit: u32,
    ) -> Result<AssetPage, DbError> {
        browse::browse_assets(self, after, limit)
    }

    pub fn search_assets(
        &self,
        query: &str,
        after: Option<i64>,
        limit: u32,
    ) -> Result<SearchAssetPage, DbError> {
        search::search_asset_page(self, query, after, limit)
    }
}

impl Deref for PooledReader {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("connection is present until drop")
    }
}

impl Drop for PooledReader {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        // A connection left inside a transaction would pin an old snapshot.
        let reusable = connection.is_autocommit();
        if reusable {
            lock(&self.shared.state).idle.push(connection);
        } else {
            // Close before releasing the slot, so the actual open-connection
            // count never briefly exceeds the configured maximum.
            drop(connection);
            lock(&self.shared.state).open -= 1;
        }
        self.shared.returned.notify_one();
    }
}

/// Pool bookkeeping stays consistent across a panic, so poisoning is ignored.
fn lock(state: &Mutex<PoolState>) -> MutexGuard<'_, PoolState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use rusqlite::{Connection, params};
    use uuid::Uuid;

    use crate::test_support::{key, register};
    use crate::{Database, DatabaseWriter, DbError};

    use super::{MAX_READ_CONNECTIONS, ReadPool, ReadPoolOptions, lock};

    fn library() -> (tempfile::TempDir, PathBuf, Database) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let database = Database::open(&path).unwrap();
        (directory, path, database)
    }

    fn options(max_connections: usize, acquire_timeout: Duration) -> ReadPoolOptions {
        ReadPoolOptions {
            max_connections,
            acquire_timeout,
            ..ReadPoolOptions::default()
        }
    }

    #[test]
    fn pool_never_exceeds_its_bound_and_times_out_when_exhausted() {
        let (_directory, path, _database) = library();
        let pool = ReadPool::open(&path, options(2, Duration::from_millis(50))).unwrap();
        let first = pool.get().unwrap();
        let second = pool.get().unwrap();
        assert!(matches!(pool.get(), Err(DbError::ReadPoolTimeout)));
        drop(first);
        let third = pool.get().unwrap();
        drop((second, third));
        assert_eq!(lock(&pool.shared.state).open, 2);

        let pool = ReadPool::open(&path, options(2, Duration::from_secs(10))).unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let (pool, active, peak) = (pool.clone(), active.clone(), peak.clone());
                thread::spawn(move || {
                    for _ in 0..20 {
                        let reader = pool.get().unwrap();
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        reader.browse_assets(None, 10).unwrap();
                        thread::sleep(Duration::from_millis(1));
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 2);
        let state = lock(&pool.shared.state);
        assert!(state.open <= 2);
        assert_eq!(state.idle.len(), state.open);
    }

    #[test]
    fn readers_neither_wait_for_nor_see_an_open_write_transaction() {
        let (_directory, path, mut database) = library();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        register(&mut database, source, "a.raw", 1, 0);
        let (writer, writer_thread) = DatabaseWriter::spawn(database).unwrap();
        // With no busy timeout, any lock wait would surface as an error.
        let pool = ReadPool::open(
            &path,
            ReadPoolOptions {
                busy_timeout: Duration::ZERO,
                ..ReadPoolOptions::default()
            },
        )
        .unwrap();

        let (ready_tx, ready_rx) = mpsc::channel();
        let (commit_tx, commit_rx) = mpsc::channel::<()>();
        let background = writer.clone();
        let pending = thread::spawn(move || {
            const INSERT_ASSET: &str = "INSERT INTO content_assets(id, hash_algorithm, \
                content_hash, byte_length) VALUES (?1, 'blake3', zeroblob(32), 12)";
            const INSERT_LOCATION: &str = "INSERT INTO file_locations(id, asset_id, source_id, \
                relative_path_key, relative_display_path, byte_length, modified_ns) \
                VALUES (?1, ?2, ?3, X'622E726177', 'b.raw', 12, 0)";
            let location = Uuid::new_v4().to_string();
            background
                .call_blocking(move |db| {
                    let asset = Uuid::new_v4().to_string();
                    let connection = &db.connection;
                    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
                    connection.execute(INSERT_ASSET, [&asset]).unwrap();
                    connection
                        .execute(
                            INSERT_LOCATION,
                            params![location, asset, source.to_string()],
                        )
                        .unwrap();
                    ready_tx.send(()).unwrap();
                    commit_rx.recv().unwrap();
                    connection.execute_batch("COMMIT").unwrap();
                })
                .unwrap();
        });

        ready_rx.recv().unwrap();
        let readers: Vec<_> = (0..3)
            .map(|_| {
                let pool = pool.clone();
                thread::spawn(move || pool.get().unwrap().browse_assets(None, 10).unwrap())
            })
            .collect();
        for reader in readers {
            assert_eq!(reader.join().unwrap().assets.len(), 1);
        }
        commit_tx.send(()).unwrap();
        pending.join().unwrap();

        let page = pool.get().unwrap().browse_assets(None, 10).unwrap();
        assert_eq!(page.assets.len(), 2);
        let counts = writer.call_blocking(|db| db.counts()).unwrap().unwrap();
        assert_eq!(counts.unique_images, 2);
        drop(writer);
        writer_thread.join();
    }

    #[test]
    fn read_connections_refuse_writes() {
        let (_directory, path, mut database) = library();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        register(&mut database, source, "a.raw", 1, 0);
        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let reader = pool.get().unwrap();
        assert!(reader.execute("DELETE FROM file_locations", []).is_err());
        let bypass = "PRAGMA query_only = OFF; DELETE FROM file_locations";
        assert!(reader.execute_batch(bypass).is_err());
        drop(reader);
        assert_eq!(database.counts().unwrap().file_copies, 1);
    }

    #[test]
    fn pool_refuses_unmigrated_or_non_wal_databases_without_migrating() {
        let directory = tempfile::tempdir().unwrap();
        let unmigrated = directory.path().join("unmigrated.sqlite");
        // Keep a writer-side connection open, as the application would.
        let plain = Connection::open(&unmigrated).unwrap();
        plain.pragma_update(None, "journal_mode", "WAL").unwrap();
        plain.execute_batch("CREATE TABLE unrelated (x)").unwrap();
        let opened = ReadPool::open(&unmigrated, ReadPoolOptions::default());
        assert!(
            matches!(opened, Err(DbError::SchemaNotMigrated(0))),
            "{opened:?}"
        );
        let migrations_created: bool = plain
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'schema_migrations')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!migrations_created);

        let rollback = directory.path().join("rollback.sqlite");
        Connection::open(&rollback)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (x)")
            .unwrap();
        assert!(matches!(
            ReadPool::open(&rollback, ReadPoolOptions::default()),
            Err(DbError::NotWal)
        ));

        let missing = directory.path().join("missing.sqlite");
        assert!(ReadPool::open(&missing, ReadPoolOptions::default()).is_err());
        assert!(!missing.exists());

        let (_library_directory, path, _database) = library();
        for size in [0, MAX_READ_CONNECTIONS + 1] {
            assert!(matches!(
                ReadPool::open(&path, options(size, Duration::from_secs(1))),
                Err(DbError::InvalidReadPoolSize(invalid)) if invalid == size
            ));
        }
    }
}
