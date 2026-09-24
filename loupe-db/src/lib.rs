//! SQLite authority for source and content identity records.

use std::time::Duration;

use loupe_core::{ContentHash, HashAlgorithm};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use thiserror::Error;
use uuid::Uuid;

const INITIAL_MIGRATION: &str = include_str!("../migrations/0001_initial.sql");
const JOBS_MIGRATION: &str = include_str!("../migrations/0002_jobs.sql");
const SEARCH_MIGRATION: &str = include_str!("../migrations/0003_search.sql");
const SCHEMA_VERSION: i64 = 3;

mod jobs;
pub use jobs::{JobClaim, JobState};
mod search;
pub use search::{SearchDocument, SearchHit};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("database schema version {0} is newer than this application")]
    UnsupportedSchema(i64),
    #[error("file length exceeds SQLite integer range")]
    FileTooLarge,
    #[error("stored identifier is invalid: {0}")]
    InvalidId(#[from] uuid::Error),
    #[error("job payload is not valid JSON: {0}")]
    InvalidJobPayload(#[from] serde_json::Error),
    #[error("idempotency key already belongs to a different job")]
    IdempotencyConflict,
    #[error("database contains an invalid value in {0}")]
    InvalidStoredJobValue(&'static str),
}

/// A single owner serializes writes through one connection.
pub struct Database {
    connection: Connection,
}

#[derive(Debug, Eq, PartialEq)]
pub struct LibraryCounts {
    pub unique_images: u64,
    pub file_copies: u64,
    pub duplicate_copies: u64,
}

impl Database {
    pub fn open(path: &std::path::Path) -> Result<Self, DbError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: Connection) -> Result<Self, DbError> {
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let mut database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    fn migrate(&mut self) -> Result<(), DbError> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (\
             version INTEGER PRIMARY KEY, \
             applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')));",
        )?;
        let version: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        if version > SCHEMA_VERSION {
            return Err(DbError::UnsupportedSchema(version));
        }
        for (target_version, sql) in [
            (1, INITIAL_MIGRATION),
            (2, JOBS_MIGRATION),
            (3, SEARCH_MIGRATION),
        ] {
            if target_version <= version {
                continue;
            }
            let transaction = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute_batch(sql)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version) VALUES (?1)",
                [target_version],
            )?;
            transaction.commit()?;
        }
        Ok(())
    }

    /// `path_key` is an opaque, lossless native path encoding from `loupe-platform`.
    /// The display path is never used as identity.
    pub fn add_source(&mut self, path_key: &[u8], display_path: &str) -> Result<Uuid, DbError> {
        let id = Uuid::new_v4();
        self.connection.execute(
            "INSERT INTO library_sources(id, path_key, display_path) VALUES (?1, ?2, ?3) \
             ON CONFLICT(path_key) DO NOTHING",
            params![id.to_string(), path_key, display_path],
        )?;
        let stored: String = self.connection.query_row(
            "SELECT id FROM library_sources WHERE path_key = ?1",
            [path_key],
            |row| row.get(0),
        )?;
        Ok(Uuid::parse_str(&stored)?)
    }

    /// Upsert asset and location in one transaction. Existing content work remains attached
    /// to the asset when another file path contains the same complete bytes.
    pub fn register_hashed_location(
        &mut self,
        source_id: Uuid,
        relative_path_key: &[u8],
        relative_display_path: &str,
        hash: ContentHash,
        modified_at: &str,
    ) -> Result<Uuid, DbError> {
        let byte_length = i64::try_from(hash.byte_length).map_err(|_| DbError::FileTooLarge)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let proposed_asset_id = Uuid::new_v4();
        let algorithm = match hash.algorithm {
            HashAlgorithm::Blake3 => "blake3",
        };
        transaction.execute(
            "INSERT INTO content_assets(id, hash_algorithm, content_hash, byte_length) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(hash_algorithm, content_hash, byte_length) DO NOTHING",
            params![
                proposed_asset_id.to_string(),
                algorithm,
                hash.digest.as_slice(),
                byte_length
            ],
        )?;
        let stored_asset_id: String = transaction.query_row(
            "SELECT id FROM content_assets WHERE hash_algorithm = ?1 \
             AND content_hash = ?2 AND byte_length = ?3",
            params![algorithm, hash.digest.as_slice(), byte_length],
            |row| row.get(0),
        )?;
        let previous_asset_id: Option<String> = transaction
            .query_row(
                "SELECT asset_id FROM file_locations WHERE source_id = ?1 AND relative_path_key = ?2",
                params![source_id.to_string(), relative_path_key],
                |row| row.get(0),
            )
            .optional()?;
        transaction.execute(
            "INSERT INTO file_locations(id, asset_id, source_id, relative_path_key, relative_display_path, byte_length, modified_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(source_id, relative_path_key) DO UPDATE SET \
             asset_id = excluded.asset_id, byte_length = excluded.byte_length, \
             relative_display_path = excluded.relative_display_path, \
             modified_at = excluded.modified_at, availability = 'online'",
            params![
                Uuid::new_v4().to_string(),
                stored_asset_id,
                source_id.to_string(),
                relative_path_key,
                relative_display_path,
                byte_length,
                modified_at
            ],
        )?;
        transaction.execute(
            "UPDATE content_assets SET orphaned_at = NULL WHERE id = ?1",
            [&stored_asset_id],
        )?;
        if let Some(previous_id) = previous_asset_id.filter(|id| id != &stored_asset_id) {
            transaction.execute(
                "UPDATE content_assets SET orphaned_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE id = ?1 AND NOT EXISTS \
                 (SELECT 1 FROM file_locations WHERE asset_id = ?1)",
                [previous_id],
            )?;
        }
        transaction.commit()?;
        Ok(Uuid::parse_str(&stored_asset_id)?)
    }

    pub fn counts(&self) -> Result<LibraryCounts, DbError> {
        let (unique_images, file_copies): (i64, i64) = self.connection.query_row(
            "SELECT \
             (SELECT COUNT(DISTINCT asset_id) FROM file_locations), \
             (SELECT COUNT(*) FROM file_locations)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(LibraryCounts {
            unique_images: unique_images as u64,
            file_copies: file_copies as u64,
            duplicate_copies: (file_copies - unique_images) as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use loupe_core::ContentHash;

    use super::{Database, LibraryCounts};

    fn memory_db() -> Database {
        Database::from_connection(rusqlite::Connection::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn migration_and_duplicate_locations_are_idempotent() {
        let mut database = memory_db();
        database.migrate().unwrap();
        let source = database.add_source(b"/photos", "/photos").unwrap();
        assert_eq!(source, database.add_source(b"/photos", "/photos").unwrap());
        let hash = ContentHash::blake3([1; 32], 12);
        let first = database
            .register_hashed_location(source, b"a.raw", "a.raw", hash, "2026-01-01T00:00:00Z")
            .unwrap();
        let duplicate = database
            .register_hashed_location(source, b"b.raw", "b.raw", hash, "2026-01-01T00:00:00Z")
            .unwrap();
        assert_eq!(first, duplicate);
        database
            .register_hashed_location(source, b"a.raw", "a.raw", hash, "2026-01-01T00:00:00Z")
            .unwrap();
        assert_eq!(
            database.counts().unwrap(),
            LibraryCounts {
                unique_images: 1,
                file_copies: 2,
                duplicate_copies: 1,
            }
        );
    }

    #[test]
    fn changed_content_relinks_location_and_orphans_old_asset() {
        let mut database = memory_db();
        let source = database.add_source(b"/photos", "/photos").unwrap();
        let old = database
            .register_hashed_location(
                source,
                b"a.raw",
                "a.raw",
                ContentHash::blake3([1; 32], 12),
                "2026-01-01T00:00:00Z",
            )
            .unwrap();
        let new = database
            .register_hashed_location(
                source,
                b"a.raw",
                "a.raw",
                ContentHash::blake3([2; 32], 12),
                "2026-01-02T00:00:00Z",
            )
            .unwrap();
        assert_ne!(old, new);
        assert_eq!(database.counts().unwrap().unique_images, 1);
        let orphaned: Option<String> = database
            .connection
            .query_row(
                "SELECT orphaned_at FROM content_assets WHERE id = ?1",
                [old.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(orphaned.is_some());
    }

    #[test]
    fn failed_location_insert_rolls_back_new_asset() {
        let mut database = memory_db();
        let missing_source = uuid::Uuid::new_v4();
        assert!(
            database
                .register_hashed_location(
                    missing_source,
                    b"a.raw",
                    "a.raw",
                    ContentHash::blake3([1; 32], 12),
                    "2026-01-01T00:00:00Z"
                )
                .is_err()
        );
        let asset_count: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM content_assets", [], |row| row.get(0))
            .unwrap();
        assert_eq!(asset_count, 0);
    }

    #[test]
    fn migration_and_data_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let source = {
            let mut database = Database::open(&path).unwrap();
            let source = database.add_source(b"\xff/photos", "photos").unwrap();
            database
                .register_hashed_location(
                    source,
                    b"\xff.raw",
                    "photo.raw",
                    ContentHash::blake3([3; 32], 42),
                    "2026-01-01T00:00:00Z",
                )
                .unwrap();
            source
        };
        let mut reopened = Database::open(&path).unwrap();
        assert_eq!(
            reopened.add_source(b"\xff/photos", "photos").unwrap(),
            source
        );
        assert_eq!(reopened.counts().unwrap().unique_images, 1);
    }
}
