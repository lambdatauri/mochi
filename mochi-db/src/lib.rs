//! SQLite authority for source and content identity records.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mochi_core::{FileIdentity, HashAlgorithm, HashedLocation, MediaKind, PathKey};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use thiserror::Error;
use uuid::Uuid;

const INITIAL_MIGRATION: &str = include_str!("../migrations/0001_initial.sql");
const JOBS_MIGRATION: &str = include_str!("../migrations/0002_jobs.sql");
const SEARCH_MIGRATION: &str = include_str!("../migrations/0003_search.sql");
const RECONCILIATION_MIGRATION: &str = include_str!("../migrations/0004_reconciliation.sql");
const JOB_ERRORS_MIGRATION: &str = include_str!("../migrations/0005_job_errors.sql");
const BROWSE_INDEX_MIGRATION: &str = include_str!("../migrations/0006_browse_index.sql");
const PREVIEWS_MIGRATION: &str = include_str!("../migrations/0007_previews.sql");
const ANNOTATIONS_MIGRATION: &str = include_str!("../migrations/0008_annotations.sql");
const GROUPS_SETTINGS_MIGRATION: &str = include_str!("../migrations/0009_groups_settings.sql");
const ORPHANS_MIGRATION: &str = include_str!("../migrations/0010_orphans.sql");
const PREVIEW_CONVERSION_MIGRATION: &str =
    include_str!("../migrations/0011_preview_conversion.sql");
const SOURCE_INDEXING_MIGRATION: &str = include_str!("../migrations/0012_source_indexing.sql");
const SOURCE_VOLUMES_MIGRATION: &str = include_str!("../migrations/0013_source_volumes.sql");
const HASH_PROGRESS_BYTES_MIGRATION: &str =
    include_str!("../migrations/0014_hash_progress_bytes.sql");
const HASH_CLAIM_BY_SOURCE_MIGRATION: &str =
    include_str!("../migrations/0015_hash_claim_by_source.sql");
const ANALYSIS_PLUGINS_MIGRATION: &str = include_str!("../migrations/0016_analysis_plugins.sql");
const VISION_EMBEDDINGS_MIGRATION: &str = include_str!("../migrations/0017_vision_embeddings.sql");
const ANIMAL_DETECTIONS_MIGRATION: &str = include_str!("../migrations/0018_animal_detections.sql");
const LOCATION_AVAILABILITY_INDEX_MIGRATION: &str =
    include_str!("../migrations/0019_location_availability_index.sql");
const PROCESSED_IMAGES_MIGRATION: &str = include_str!("../migrations/0020_processed_images.sql");
const ANIMAL_TRIGGER_V2_MIGRATION: &str = include_str!("../migrations/0021_animal_trigger_v2.sql");
const SCHEMA_VERSION: i64 = 21;

mod ai;
pub use ai::{
    AnalysisProgress, AnalysisRequest, ModelProfileRecord, RunningAnalysis, RuntimeRecord,
    analysis_asset_from_payload,
};
mod annotations;
mod settings;
pub use settings::{
    BackendPreference, Language, LightroomWine, MovedModelProfile, Settings, SettingsPatch,
    StorageKind, Theme,
};
mod groups;
pub use groups::{
    GroupDetail, GroupHandoff, GroupIndexEntry, GroupSummary, HandoffAsset, HandoffLocation,
    InheritedTag,
};
mod duplicates;
pub use duplicates::{DuplicateImage, DuplicateLocation, DuplicatePage, DuplicateSummary};
mod export;
mod import;
pub use import::{
    ImportAdoption, KeyConverter, LibraryFileError, LibraryFileSummary, inspect_library_file,
};
mod filter;
pub use filter::{ApertureBucket, FocalBucket, IsoBucket, LibraryFilter};
mod facet_index;
mod facets;
pub use annotations::{NewAnalysis, TagEdits};
pub use facet_index::{FacetCounts, FacetIndex, FacetSnapshot};
pub use facets::{FacetValue, LibraryFacets};
mod jobs;
pub use jobs::{JobCursor, JobOrigin, JobRow, JobTarget, MAX_JOB_ATTEMPTS};
mod projection_queue;
pub use projection_queue::{ProjectionJob, projection_job_from_payload};
mod plugins;
pub use plugins::{PluginJob, PluginRun, PluginStatus, plugin_job_from_payload};
mod probes;
pub use probes::{CapabilityProbe, ProbeKey, ProbeOutcome};
mod reconcile;
pub use reconcile::hash_request_from_payload;
mod browse;
pub use browse::{
    AssetAvailability, AssetCursor, AssetPage, LibraryAsset, MAX_BROWSE_PAGE, PreviewState,
};
mod lookups;
pub use lookups::MAX_KEYWORD_SUGGESTIONS;
mod animals;
mod read_pool;
pub use animals::{
    AnimalCounts, AnimalInstallation, AnimalRequest, NewAnimals, animal_job_from_payload,
};
mod vision;
pub use read_pool::{MAX_READ_CONNECTIONS, PooledReader, ReadPool, ReadPoolOptions};
pub use vision::{
    EmbeddingModel, NewEmbedding, SceneCounts, SceneInstallation, SceneRequest,
    vision_job_from_payload,
};
mod previews;
pub use previews::{
    PreviewCandidate, PreviewRecord, StoredPreviewImage, preview_asset_from_payload,
};
mod on_this_day;
mod search;
mod sequences;
mod sources;
mod views;
mod writer;
pub use on_this_day::DayInYear;
pub use search::{SearchDocument, SearchHit};
pub use sources::{
    RemovedSource, SampledLocation, SourceAddition, SourceRecord, SourceRelocation,
    SourceRemovalImpact, SourceRemovalMode, SourceVolume, scan_request_from_payload,
    scan_source_from_payload,
};
pub use views::{
    AssetDetail, Dashboard, IndexingProgress, LocationAvailability, LocationView, QueueDepth,
    SourceSummary,
};
pub use writer::{DatabaseWriter, WriteGeneration, WriterError, WriterThread};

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
    InvalidStoredValue(&'static str),
    #[error("hash length does not match the fingerprinted file length")]
    LengthMismatch,
    #[error("modification time is outside the storable range")]
    TimestampOutOfRange,
    #[error("scan generation exceeds SQLite integer range")]
    GenerationOutOfRange,
    #[error("library source does not exist")]
    UnknownSource,
    #[error("hash job payload is invalid")]
    InvalidHashRequest,
    #[error("scan generation {scan} was superseded by generation {current}")]
    StaleScan { scan: u64, current: u64 },
    #[error("read pool size {0} is outside 1..={max}", max = MAX_READ_CONNECTIONS)]
    InvalidReadPoolSize(usize),
    #[error("timed out waiting for a read connection")]
    ReadPoolTimeout,
    #[error("database schema version {0} has not been migrated by the writer")]
    SchemaNotMigrated(i64),
    #[error("read connections require a WAL-mode database")]
    NotWal,
    #[error(transparent)]
    Annotation(#[from] mochi_core::annotations::AnnotationError),
    #[error("the image does not exist")]
    UnknownAsset,
    #[error("the analysis plugin does not exist")]
    UnknownPlugin,
    #[error("a bulk edit is limited to 10,000 images")]
    ScopeTooLarge,
    #[error("a bulk edit is still being applied")]
    BulkEditPending,
    #[error("there is no bulk edit to undo")]
    NothingToUndo,
    #[error("group name is already used")]
    GroupNameTaken,
    #[error("group does not exist")]
    UnknownGroup,
    #[error("group name must have 1 to 120 characters")]
    InvalidGroupName,
    #[error("the export path is not valid Unicode")]
    NonUtf8ExportPath,
}

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const WAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;

/// A single owner serializes writes through one connection.
pub struct Database {
    connection: Connection,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibraryCounts {
    pub unique_images: u64,
    pub file_copies: u64,
    pub duplicate_copies: u64,
    /// Unique images whose every retained location is offline.
    pub offline_images: u64,
    /// Unique images in the Processed section (ADR 0034); included in
    /// `unique_images`.
    pub processed_images: u64,
}

impl Database {
    pub fn open(path: &std::path::Path) -> Result<Self, DbError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        // In WAL mode NORMAL never corrupts the database; a power loss can only
        // drop the last commits, which idempotent jobs and rescans redo. FULL
        // would fsync every commit on the single writer (ADR 0032).
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        // Shrink the WAL back to this size whenever SQLite restarts it.
        connection.pragma_update(None, "journal_size_limit", WAL_SIZE_LIMIT)?;
        Self::from_connection(connection)
    }

    /// Rows inserted, updated or deleted on this connection since it opened.
    pub(crate) fn total_changes(&self) -> u64 {
        self.connection.total_changes()
    }

    /// Checkpoint the whole WAL and truncate it, waiting briefly for readers.
    /// Busy readers are not an error; the next attempt retries.
    pub(crate) fn truncate_wal(&self) {
        let _ = self.connection.busy_timeout(Duration::from_millis(200));
        let result = self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            });
        let _ = self.connection.busy_timeout(BUSY_TIMEOUT);
        match result {
            Ok((busy, frames)) => tracing::debug!(busy, frames, "wal checkpoint"),
            Err(error) => tracing::debug!(%error, "wal checkpoint failed"),
        }
    }

    fn from_connection(connection: Connection) -> Result<Self, DbError> {
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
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
            (4, RECONCILIATION_MIGRATION),
            (5, JOB_ERRORS_MIGRATION),
            (6, BROWSE_INDEX_MIGRATION),
            (7, PREVIEWS_MIGRATION),
            (8, ANNOTATIONS_MIGRATION),
            (9, GROUPS_SETTINGS_MIGRATION),
            (10, ORPHANS_MIGRATION),
            (11, PREVIEW_CONVERSION_MIGRATION),
            (12, SOURCE_INDEXING_MIGRATION),
            (13, SOURCE_VOLUMES_MIGRATION),
            (14, HASH_PROGRESS_BYTES_MIGRATION),
            (15, HASH_CLAIM_BY_SOURCE_MIGRATION),
            (16, ANALYSIS_PLUGINS_MIGRATION),
            (17, VISION_EMBEDDINGS_MIGRATION),
            (18, ANIMAL_DETECTIONS_MIGRATION),
            (19, LOCATION_AVAILABILITY_INDEX_MIGRATION),
            (20, PROCESSED_IMAGES_MIGRATION),
            (21, ANIMAL_TRIGGER_V2_MIGRATION),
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

    /// `path_key` is an opaque, lossless native path encoding from `mochi-platform`.
    /// The display path is never used as identity.
    pub fn add_source(&mut self, path_key: &PathKey, display_path: &str) -> Result<Uuid, DbError> {
        let id = Uuid::new_v4();
        self.connection.execute(
            "INSERT INTO library_sources(id, path_key, display_path) VALUES (?1, ?2, ?3) \
             ON CONFLICT(path_key) DO NOTHING",
            params![id.to_string(), path_key.as_bytes(), display_path],
        )?;
        let stored: String = self.connection.query_row(
            "SELECT id FROM library_sources WHERE path_key = ?1",
            [path_key.as_bytes()],
            |row| row.get(0),
        )?;
        Ok(Uuid::parse_str(&stored)?)
    }

    /// Upsert asset and location in one transaction. Existing content work remains attached
    /// to the asset when another file path contains the same complete bytes. A trustworthy
    /// fingerprint also records the hash for later reuse by the same physical file.
    pub fn register_hashed_location(
        &mut self,
        location: &HashedLocation<'_>,
    ) -> Result<Uuid, DbError> {
        let hash = location.hash;
        let fingerprint = location.fingerprint;
        if hash.byte_length != fingerprint.byte_length {
            return Err(DbError::LengthMismatch);
        }
        let byte_length = sql_length(hash.byte_length)?;
        let modified_ns = unix_nanos(fingerprint.modified_at)?;
        let generation = sql_generation(location.generation)?;
        let identity = fingerprint.identity.as_ref().map(FileIdentity::as_bytes);
        let algorithm = algorithm_name(hash.algorithm);
        let source_id = location.source_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM library_sources WHERE id = ?1)",
            [&source_id],
            |row| row.get(0),
        )?;
        if !found {
            return Err(DbError::UnknownSource);
        }
        transaction.execute(
            "INSERT INTO content_assets(id, hash_algorithm, content_hash, byte_length, \
             media_kind, taken_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(hash_algorithm, content_hash, byte_length) DO NOTHING",
            params![
                Uuid::new_v4().to_string(),
                algorithm,
                hash.digest.as_slice(),
                byte_length,
                MediaKind::of_display_path(location.display_path).as_str(),
                modified_ns.div_euclid(1_000_000_000),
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
                params![source_id, location.relative_path.as_bytes()],
                |row| row.get(0),
            )
            .optional()?;
        transaction.execute(
            "INSERT INTO file_locations(id, asset_id, source_id, relative_path_key, \
             relative_display_path, byte_length, modified_ns, file_identity, last_seen_generation) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(source_id, relative_path_key) DO UPDATE SET \
             asset_id = excluded.asset_id, byte_length = excluded.byte_length, \
             relative_display_path = excluded.relative_display_path, \
             modified_ns = excluded.modified_ns, file_identity = excluded.file_identity, \
             last_seen_generation = MAX(last_seen_generation, excluded.last_seen_generation), \
             availability = 'online'",
            params![
                Uuid::new_v4().to_string(),
                stored_asset_id,
                source_id,
                location.relative_path.as_bytes(),
                location.display_path,
                byte_length,
                modified_ns,
                identity,
                generation
            ],
        )?;
        if let Some(identity) = identity {
            transaction.execute(
                "INSERT INTO location_hash_cache(file_identity, byte_length, modified_ns, \
                 hash_algorithm, content_hash) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(file_identity) DO UPDATE SET \
                 byte_length = excluded.byte_length, modified_ns = excluded.modified_ns, \
                 hash_algorithm = excluded.hash_algorithm, content_hash = excluded.content_hash, \
                 verified_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![
                    identity,
                    byte_length,
                    modified_ns,
                    algorithm,
                    hash.digest.as_slice()
                ],
            )?;
        }
        transaction.execute(
            "UPDATE content_assets SET orphaned_at = NULL, orphan_display_path = NULL WHERE id = ?1",
            [&stored_asset_id],
        )?;
        previews::enqueue_if_missing(&transaction, &stored_asset_id)?;
        let previous = previous_asset_id.filter(|id| id != &stored_asset_id);
        if let Some(previous_id) = &previous {
            reconcile::orphan_if_unretained(&transaction, previous_id)?;
        }
        // File names are searchable at once; the old asset loses this path.
        let vocabulary = annotations::load_vocabulary(&transaction)?;
        annotations::write_projection(&transaction, &stored_asset_id, &vocabulary)?;
        if let Some(previous_id) = &previous {
            annotations::write_projection(&transaction, previous_id, &vocabulary)?;
        }
        transaction.commit()?;
        Ok(Uuid::parse_str(&stored_asset_id)?)
    }

    /// Statistics over retained locations; a location marked missing is no longer a copy.
    pub fn counts(&self) -> Result<LibraryCounts, DbError> {
        views::library_counts(&self.connection)
    }
}

const fn algorithm_name(algorithm: HashAlgorithm) -> &'static str {
    match algorithm {
        HashAlgorithm::Blake3 => "blake3",
    }
}

fn sql_length(length: u64) -> Result<i64, DbError> {
    i64::try_from(length).map_err(|_| DbError::FileTooLarge)
}

fn sql_generation(generation: u64) -> Result<i64, DbError> {
    i64::try_from(generation).map_err(|_| DbError::GenerationOutOfRange)
}

/// Nanoseconds since the Unix epoch, which covers 1677 through 2262.
fn unix_nanos(time: SystemTime) -> Result<i64, DbError> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok(),
        Err(before) => i128::try_from(before.duration().as_nanos())
            .ok()
            .map(|n| -n),
    };
    nanos
        .and_then(|n| i64::try_from(n).ok())
        .ok_or(DbError::TimestampOutOfRange)
}

impl Database {
    #[cfg(test)]
    pub(crate) fn open_in_memory_for_tests() -> Self {
        Self::from_connection(Connection::open_in_memory().unwrap()).unwrap()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use mochi_core::{ContentHash, FileIdentity, FileLocatorFingerprint, PathKey};
    use uuid::Uuid;

    use mochi_core::HashedLocation;

    use crate::Database;

    pub fn key(value: &str) -> PathKey {
        PathKey::from_bytes(value.as_bytes().to_vec())
    }

    pub fn time(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    pub fn fingerprint(
        identity: Option<&[u8]>,
        byte_length: u64,
        modified_at: SystemTime,
    ) -> FileLocatorFingerprint {
        FileLocatorFingerprint {
            identity: identity.map(|bytes| FileIdentity::from_bytes(bytes.to_vec())),
            byte_length,
            modified_at,
            reuse_by_path: false,
        }
    }

    /// Register `path` with content `digest` (length 12) at `generation`.
    pub fn register(
        database: &mut Database,
        source_id: Uuid,
        path: &str,
        digest: u8,
        generation: u64,
    ) -> Uuid {
        register_with(
            database,
            source_id,
            path,
            ContentHash::blake3([digest; 32], 12),
            &fingerprint(None, 12, time(1)),
            generation,
        )
    }

    pub fn register_with(
        database: &mut Database,
        source_id: Uuid,
        path: &str,
        hash: ContentHash,
        fingerprint: &FileLocatorFingerprint,
        generation: u64,
    ) -> Uuid {
        database
            .register_hashed_location(&HashedLocation {
                source_id,
                relative_path: &key(path),
                display_path: path,
                hash,
                fingerprint,
                generation,
            })
            .unwrap()
    }

    pub fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    /// Record a completed analysis with the default test model and prompt.
    pub fn analyze(database: &mut Database, asset: Uuid, tags: &[&str], categories: &[&str]) {
        analyze_with(database, asset, "bonsai-27b-q1", tags, categories);
    }

    pub fn analyze_with(
        database: &mut Database,
        asset: Uuid,
        model: &str,
        tags: &[&str],
        categories: &[&str],
    ) {
        let (tags, categories) = (strings(tags), strings(categories));
        database
            .record_analysis(
                asset,
                &crate::NewAnalysis {
                    model_identity: model,
                    prompt_version: "loupe-photo-v3",
                    preview_sha256: None,
                    description: "A dog on grass.",
                    tags: &tags,
                    categories: &categories,
                    duration_ms: 5000,
                },
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::{ContentHash, PathKey};

    use super::test_support::{fingerprint, key, register, register_with, time};
    use mochi_core::HashedLocation;

    use super::{Database, DbError, LibraryCounts};

    fn orphaned_at(database: &Database, asset: uuid::Uuid) -> Option<String> {
        database
            .connection
            .query_row(
                "SELECT orphaned_at FROM content_assets WHERE id = ?1",
                [asset.to_string()],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn opened_databases_cap_the_wal_size() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let limit: i64 = database
            .connection
            .query_row("PRAGMA journal_size_limit", [], |row| row.get(0))
            .unwrap();
        assert_eq!(limit, super::WAL_SIZE_LIMIT);
    }

    #[test]
    fn locations_are_indexed_by_asset_and_availability() {
        let database = Database::open_in_memory_for_tests();
        let indexes: Vec<String> = database
            .connection
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'file_locations' AND name LIKE 'file_locations_asset%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(indexes, ["file_locations_asset_availability"]);
        let plan: String = database
            .connection
            .query_row(
                "EXPLAIN QUERY PLAN SELECT COUNT(*) FROM file_locations \
                 WHERE availability != 'missing'",
                [],
                |row| row.get(3),
            )
            .unwrap();
        assert!(plan.contains("COVERING INDEX"), "{plan}");
    }

    #[test]
    fn opened_databases_sync_at_wal_checkpoints_only() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let synchronous: i64 = database
            .connection
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        // 1 is NORMAL.
        assert_eq!(synchronous, 1);
    }

    #[test]
    fn migration_and_duplicate_locations_are_idempotent() {
        let mut database = Database::open_in_memory_for_tests();
        database.migrate().unwrap();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        assert_eq!(
            source,
            database.add_source(&key("/photos"), "/photos").unwrap()
        );
        let first = register(&mut database, source, "a.raw", 1, 0);
        let duplicate = register(&mut database, source, "b.raw", 1, 0);
        assert_eq!(first, duplicate);
        register(&mut database, source, "a.raw", 1, 0);
        assert_eq!(
            database.counts().unwrap(),
            LibraryCounts {
                unique_images: 1,
                file_copies: 2,
                duplicate_copies: 1,
                offline_images: 0,
                processed_images: 0,
            }
        );
    }

    #[test]
    fn processed_images_migration_backfills_and_keeps_previews() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut database = Database::open(&path).unwrap();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let captured = register_with(
            &mut database,
            source,
            "a.nef",
            ContentHash::blake3([1; 32], 12),
            &fingerprint(None, 12, time(5_000)),
            0,
        );
        let modified = register_with(
            &mut database,
            source,
            "b.nef",
            ContentHash::blake3([2; 32], 12),
            &fingerprint(None, 12, time(7_000)),
            0,
        );
        database
            .connection
            .execute_batch(&format!(
                "INSERT INTO asset_raw_metadata(asset_id, captured_at, raw_width, raw_height) \
                 VALUES ('{captured}', 1234, 1, 1); \
                 INSERT INTO previews(asset_id, generator_version, status, error_kind) \
                 VALUES ('{captured}', 'v', 'failed', 'corrupt'); \
                 DROP INDEX content_assets_kind_discovered; DROP INDEX content_assets_kind_taken; \
                 ALTER TABLE content_assets DROP COLUMN taken_at; \
                 ALTER TABLE content_assets DROP COLUMN media_kind; \
                 DELETE FROM schema_migrations WHERE version >= 20;"
            ))
            .unwrap();
        drop(database);

        let upgraded = Database::open(&path).unwrap();
        let row = |id: uuid::Uuid| -> (String, i64) {
            upgraded
                .connection
                .query_row(
                    "SELECT media_kind, taken_at FROM content_assets WHERE id = ?1",
                    [id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        };
        assert_eq!(row(captured), ("raw".to_owned(), 1234));
        assert_eq!(row(modified), ("raw".to_owned(), 7_000));
        let previews: i64 = upgraded
            .connection
            .query_row("SELECT COUNT(*) FROM previews", [], |row| row.get(0))
            .unwrap();
        assert_eq!(previews, 1);
    }

    #[test]
    fn browse_index_migration_upgrades_existing_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let database = Database::open(&path).unwrap();
        database
            .connection
            .execute_batch(
                // Recreate a version-5 database: undo every later migration.
                "DROP INDEX content_assets_kind_discovered; DROP INDEX content_assets_kind_taken; \
                 ALTER TABLE content_assets DROP COLUMN taken_at; \
                 ALTER TABLE content_assets DROP COLUMN media_kind; \
                 DROP TABLE asset_animals; DROP TABLE asset_embeddings; DROP TABLE plugin_results; \
                 ALTER TABLE library_sources DROP COLUMN volume_label; \
                 ALTER TABLE library_sources DROP COLUMN volume_relative_key; \
                 DROP INDEX jobs_source_progress; \
                 ALTER TABLE library_sources DROP COLUMN indexing_paused; \
                 DROP INDEX jobs_updated_id; DROP TABLE asset_group_tags; DROP TABLE asset_group_members; \
                 DROP TABLE asset_groups; DROP TABLE installed_runtimes; \
                 DROP TABLE model_profiles; DROP TABLE settings; \
                 ALTER TABLE jobs DROP COLUMN origin; \
                 ALTER TABLE library_sources DROP COLUMN analysis_mode; \
                 ALTER TABLE content_assets DROP COLUMN orphan_display_path; \
                 DROP TABLE bulk_edit_prior_rows; DROP TABLE bulk_edit_assets; \
                 DROP TABLE bulk_edit_batches; DROP TABLE projection_dirty; \
                 DROP TABLE asset_categories; DROP TABLE asset_keywords; \
                 DROP TABLE vocabulary_rules; DROP TABLE asset_category_edits; \
                 DROP TABLE asset_tag_edits; DROP TABLE asset_description_overrides; \
                 DROP TABLE location_keywords; DROP TABLE analysis_tags; \
                 DROP TABLE analyses; DROP TABLE keywords; \
                 DROP TABLE asset_raw_metadata; DROP TABLE previews; \
                 DROP INDEX content_assets_discovered_at_id; \
                 DELETE FROM schema_migrations WHERE version >= 6;",
            )
            .unwrap();
        drop(database);

        let upgraded = Database::open(&path).unwrap();
        let index_count: i64 = upgraded
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND name = 'content_assets_discovered_at_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index_count, 1);
        let version: i64 = upgraded
            .connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::SCHEMA_VERSION);
    }

    #[test]
    fn migration_fourteen_keeps_queued_hash_jobs_without_sizes() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY)")
            .unwrap();
        for (version, sql) in [
            (1, super::INITIAL_MIGRATION),
            (2, super::JOBS_MIGRATION),
            (3, super::SEARCH_MIGRATION),
            (4, super::RECONCILIATION_MIGRATION),
            (5, super::JOB_ERRORS_MIGRATION),
            (6, super::BROWSE_INDEX_MIGRATION),
            (7, super::PREVIEWS_MIGRATION),
            (8, super::ANNOTATIONS_MIGRATION),
            (9, super::GROUPS_SETTINGS_MIGRATION),
            (10, super::ORPHANS_MIGRATION),
            (11, super::PREVIEW_CONVERSION_MIGRATION),
            (12, super::SOURCE_INDEXING_MIGRATION),
            (13, super::SOURCE_VOLUMES_MIGRATION),
        ] {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO schema_migrations(version) VALUES (?1)",
                    [version],
                )
                .unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
                 VALUES ('old', 'full_file_hashing', 'old', \
                 '{\"source_id\":\"s\",\"generation\":1}', 0)",
            )
            .unwrap();
        let mut upgraded = Database::from_connection(connection).unwrap();
        let old: Option<i64> = upgraded
            .connection
            .query_row(
                "SELECT progress_bytes FROM jobs WHERE id = 'old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(old, None);
        upgraded
            .enqueue_job(
                mochi_core::JobKind::FullFileHashing,
                "new",
                r#"{"source_id":"s","generation":1,"byte_length":25000000}"#,
                0,
            )
            .unwrap();
        let new: Option<i64> = upgraded
            .connection
            .query_row(
                "SELECT progress_bytes FROM jobs WHERE idempotency_key = 'new'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(new, Some(25_000_000));
    }

    #[test]
    fn migration_seventeen_keeps_every_job_and_accepts_embeddings() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY)")
            .unwrap();
        for (version, sql) in [
            (1, super::INITIAL_MIGRATION),
            (2, super::JOBS_MIGRATION),
            (3, super::SEARCH_MIGRATION),
            (4, super::RECONCILIATION_MIGRATION),
            (5, super::JOB_ERRORS_MIGRATION),
            (6, super::BROWSE_INDEX_MIGRATION),
            (7, super::PREVIEWS_MIGRATION),
            (8, super::ANNOTATIONS_MIGRATION),
            (9, super::GROUPS_SETTINGS_MIGRATION),
            (10, super::ORPHANS_MIGRATION),
            (11, super::PREVIEW_CONVERSION_MIGRATION),
            (12, super::SOURCE_INDEXING_MIGRATION),
            (13, super::SOURCE_VOLUMES_MIGRATION),
            (14, super::HASH_PROGRESS_BYTES_MIGRATION),
            (15, super::HASH_CLAIM_BY_SOURCE_MIGRATION),
            (16, super::ANALYSIS_PLUGINS_MIGRATION),
        ] {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO schema_migrations(version) VALUES (?1)",
                    [version],
                )
                .unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO jobs(rowid, id, kind, idempotency_key, payload_json, state, \
                 available_at, last_error, origin, progress_bytes) VALUES (57, 'p', 'ai_plugin', \
                 'k', '{}', 'failed', 5, 'boom', 'user', 9)",
            )
            .unwrap();
        let upgraded = Database::from_connection(connection).unwrap();
        let kept: (i64, String, String, String, Option<i64>) = upgraded
            .connection
            .query_row(
                "SELECT rowid, state, last_error, origin, progress_bytes FROM jobs WHERE id = 'p'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            kept,
            (57, "failed".into(), "boom".into(), "user".into(), Some(9))
        );
        upgraded
            .connection
            .execute(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
                 VALUES ('v', 'vision_embedding', 'v', '{}', 0)",
                [],
            )
            .unwrap();
        let indexes: i64 = upgraded
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'jobs' \
                 AND name LIKE 'jobs_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 7);
        let embeddings: i64 = upgraded
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'asset_embeddings'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(embeddings, 1);
    }

    #[test]
    fn migration_eleven_keeps_every_job_and_accepts_conversions() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY)")
            .unwrap();
        for (version, sql) in [
            (1, super::INITIAL_MIGRATION),
            (2, super::JOBS_MIGRATION),
            (3, super::SEARCH_MIGRATION),
            (4, super::RECONCILIATION_MIGRATION),
            (5, super::JOB_ERRORS_MIGRATION),
            (6, super::BROWSE_INDEX_MIGRATION),
            (7, super::PREVIEWS_MIGRATION),
            (8, super::ANNOTATIONS_MIGRATION),
            (9, super::GROUPS_SETTINGS_MIGRATION),
            (10, super::ORPHANS_MIGRATION),
        ] {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO schema_migrations(version) VALUES (?1)",
                    [version],
                )
                .unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO jobs(rowid, id, kind, idempotency_key, payload_json, state, \
                 available_at, last_error, origin) VALUES (41, 'j', 'ai_analysis', 'k', '{}', \
                 'failed', 5, 'boom', 'user')",
            )
            .unwrap();
        let upgraded = Database::from_connection(connection).unwrap();
        let kept: (i64, String, String, String) = upgraded
            .connection
            .query_row(
                "SELECT rowid, state, last_error, origin FROM jobs WHERE id = 'j'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(kept, (41, "failed".into(), "boom".into(), "user".into()));
        upgraded
            .connection
            .execute(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
                 VALUES ('c', 'preview_conversion', 'c', '{}', 0)",
                [],
            )
            .unwrap();
        let indexes: i64 = upgraded
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'jobs' \
                 AND name LIKE 'jobs_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 7);
    }

    #[test]
    fn migration_nine_upgrades_version_eight() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY)")
            .unwrap();
        for (version, sql) in [
            (1, super::INITIAL_MIGRATION),
            (2, super::JOBS_MIGRATION),
            (3, super::SEARCH_MIGRATION),
            (4, super::RECONCILIATION_MIGRATION),
            (5, super::JOB_ERRORS_MIGRATION),
            (6, super::BROWSE_INDEX_MIGRATION),
            (7, super::PREVIEWS_MIGRATION),
            (8, super::ANNOTATIONS_MIGRATION),
        ] {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO schema_migrations(version) VALUES (?1)",
                    [version],
                )
                .unwrap();
        }
        let upgraded = Database::from_connection(connection).unwrap();
        let version: i64 = upgraded
            .connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(version, super::SCHEMA_VERSION);
        let source = upgraded.connection.execute(
            "INSERT INTO library_sources(id,path_key,display_path) VALUES ('s',x'01','s')",
            [],
        );
        assert!(source.is_ok());
        let mode: String = upgraded
            .connection
            .query_row(
                "SELECT analysis_mode FROM library_sources WHERE id='s'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mode, "manual");
    }

    #[test]
    fn matching_name_size_and_time_with_different_content_stay_separate() {
        let mut database = Database::open_in_memory_for_tests();
        let first = database.add_source(&key("/a"), "/a").unwrap();
        let second = database.add_source(&key("/b"), "/b").unwrap();
        let one = register(&mut database, first, "IMG_0001.CR3", 1, 0);
        let two = register(&mut database, second, "IMG_0001.CR3", 2, 0);
        assert_ne!(one, two);
        assert_eq!(database.counts().unwrap().unique_images, 2);
    }

    #[test]
    fn changed_content_relinks_location_and_orphans_old_asset() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let old = register(&mut database, source, "a.raw", 1, 0);
        let new = register(&mut database, source, "a.raw", 2, 0);
        assert_ne!(old, new);
        assert_eq!(database.counts().unwrap().unique_images, 1);
        assert!(orphaned_at(&database, old).is_some());
        assert!(orphaned_at(&database, new).is_none());
    }

    #[test]
    fn failed_location_insert_rolls_back_new_asset() {
        let mut database = Database::open_in_memory_for_tests();
        let missing_source = uuid::Uuid::new_v4();
        let fingerprint = fingerprint(Some(b"id"), 12, time(1));
        let result = database.register_hashed_location(&HashedLocation {
            source_id: missing_source,
            relative_path: &key("a.raw"),
            display_path: "a.raw",
            hash: ContentHash::blake3([1; 32], 12),
            fingerprint: &fingerprint,
            generation: 0,
        });
        assert!(result.is_err());
        let (assets, cached): (i64, i64) = database
            .connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM content_assets), \
                 (SELECT COUNT(*) FROM location_hash_cache)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((assets, cached), (0, 0));
    }

    #[test]
    fn hash_length_must_match_fingerprint() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let fingerprint = fingerprint(None, 13, time(1));
        let result = database.register_hashed_location(&HashedLocation {
            source_id: source,
            relative_path: &key("a.raw"),
            display_path: "a.raw",
            hash: ContentHash::blake3([1; 32], 12),
            fingerprint: &fingerprint,
            generation: 0,
        });
        assert!(matches!(result, Err(DbError::LengthMismatch)));
    }

    #[test]
    fn migration_and_data_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let root = PathKey::from_bytes(b"\x01\xff/photos".to_vec());
        let source = {
            let mut database = Database::open(&path).unwrap();
            let source = database.add_source(&root, "photos").unwrap();
            register_with(
                &mut database,
                source,
                "photo.raw",
                ContentHash::blake3([3; 32], 42),
                &fingerprint(None, 42, time(1)),
                0,
            );
            source
        };
        let mut reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.add_source(&root, "photos").unwrap(), source);
        assert_eq!(reopened.counts().unwrap().unique_images, 1);
    }
}
