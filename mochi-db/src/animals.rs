//! Animal-pack persistence, candidate backfill, jobs, and projection (ADR 0029).
use crate::annotations::refresh;
use crate::projection_queue::{enqueue_drain, mark_dirty};
use crate::{Database, DbError, JobOrigin};
use mochi_core::JobKind;
use mochi_core::scene::animal_candidate;
use mochi_core::vision::{
    ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION, AnimalDetection, SCENE_MODEL_IDENTITY,
    VISION_PREPROCESS_VERSION,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

const ENABLED_KEY: &str = "animal_pack_enabled";
const INSTALLATION_KEY: &str = "animal_pack_installation";

/// Verified file paths relative to the models folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalInstallation {
    pub detector: String,
    pub classifier: String,
    pub species_names: String,
    pub species_vectors: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
/// Progress for the current animal model and scene candidate version.
pub struct AnimalCounts {
    pub detected: u64,
    pub with_animals: u64,
    pub pending: u64,
    pub candidates: u64,
    pub missing: u64,
    pub unknown: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
/// Outcome for unique requested assets; unpreviewed candidates are skipped.
pub struct AnimalRequest {
    pub queued: u64,
    pub already: u64,
    pub not_candidates: u64,
}

#[derive(Clone, Copy, Debug)]
/// One detector result, including an empty successful detection set.
pub struct NewAnimals<'a> {
    pub detections: &'a [AnimalDetection],
    pub preview_sha256: Option<&'a str>,
    pub duration_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    asset_id: String,
}

pub fn animal_job_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.asset_id)?)
}
/// Queue one asset. Returns whether a job was queued; a queued or running
/// job is kept, a finished one is queued again.
fn enqueue(connection: &Connection, asset: &str, origin: JobOrigin) -> Result<bool, DbError> {
    let key =
        format!("animal_detection:{asset}:{ANIMAL_MODEL_IDENTITY}:{ANIMAL_PREPROCESS_VERSION}");
    let origin = match origin {
        JobOrigin::User => "user",
        JobOrigin::Automatic => "automatic",
    };
    let state: Option<String> = connection
        .query_row(
            "SELECT state FROM jobs WHERE idempotency_key = ?1",
            [&key],
            |row| row.get(0),
        )
        .optional()?;
    match state.as_deref() {
        Some("queued" | "running") => Ok(false),
        Some(_) => {
            connection.execute(
                "UPDATE jobs SET state = 'queued', attempts = 0, available_at = 0, \
                 lease_expires_at = NULL, lease_token = NULL, last_error = NULL, origin = ?2, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE idempotency_key = ?1",
                params![key, origin],
            )?;
            Ok(true)
        }
        None => {
            let payload = Payload {
                asset_id: asset.to_owned(),
            };
            connection.execute(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at, origin) \
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![
                    Uuid::new_v4().to_string(),
                    JobKind::AnimalDetection.as_str(),
                    key,
                    serde_json::to_string(&payload)?,
                    origin
                ],
            )?;
            Ok(true)
        }
    }
}

pub(crate) fn animal_pack_enabled(connection: &Connection) -> Result<bool, DbError> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [ENABLED_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.as_deref() == Some("true"))
}

pub(crate) fn animal_installation(
    connection: &Connection,
) -> Result<Option<AnimalInstallation>, DbError> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [INSTALLATION_KEY],
            |row| row.get(0),
        )
        .optional()?;
    stored
        .map(|value| {
            serde_json::from_str(&value)
                .map_err(|_| DbError::InvalidStoredValue("settings.animal_pack_installation"))
        })
        .transpose()
}

fn detected(connection: &Connection, asset: &str) -> Result<bool, DbError> {
    Ok(connection.query_row("SELECT EXISTS(SELECT 1 FROM asset_animals WHERE asset_id=?1 AND model_identity=?2 AND preprocess_version=?3)",
        params![asset, ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION], |r| r.get(0))?)
}

/// Called in the scene embedding transaction; backfills never queue jobs.
pub(crate) fn after_embedding(
    connection: &Connection,
    asset: &str,
    vector: &[f32],
) -> Result<(), DbError> {
    let candidate = animal_candidate(vector);
    connection.execute("UPDATE asset_embeddings SET animal_candidate=?4 WHERE asset_id=?1 AND model_identity=?2 AND preprocess_version=?3",
        params![asset, SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION, candidate])?;
    let installed: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1)",
        [INSTALLATION_KEY],
        |r| r.get(0),
    )?;
    if candidate && installed && animal_pack_enabled(connection)? && !detected(connection, asset)? {
        enqueue(connection, asset, JobOrigin::Automatic)?;
    }
    Ok(())
}

fn fill_one(connection: &Connection, asset: &str, bytes: &[u8]) -> Result<bool, DbError> {
    let candidate = animal_candidate(&crate::vision::decode(bytes));
    connection.execute("UPDATE asset_embeddings SET animal_candidate=?4 WHERE asset_id=?1 AND model_identity=?2 AND preprocess_version=?3",
        params![asset, SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION, candidate])?;
    Ok(candidate)
}

pub(crate) fn animal_tags_for(
    connection: &Connection,
    asset: &str,
) -> Result<Vec<String>, DbError> {
    if !animal_pack_enabled(connection)? {
        return Ok(Vec::new());
    }
    let json: Option<String> = connection.query_row("SELECT detections_json FROM asset_animals WHERE asset_id=?1 AND model_identity=?2 AND preprocess_version=?3",
        params![asset, ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION], |r| r.get(0)).optional()?;
    let mut tags = Vec::new();
    if let Some(json) = json {
        let detections: Vec<AnimalDetection> = serde_json::from_str(&json)
            .map_err(|_| DbError::InvalidStoredValue("asset_animals.detections_json"))?;
        for detection in detections {
            for tag in detection.tags {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
        }
    }
    Ok(tags)
}

const MISSING: &str = "SELECT e.asset_id FROM asset_embeddings e WHERE e.model_identity=?1 AND e.preprocess_version=?2 AND e.animal_candidate=1
 AND EXISTS(SELECT 1 FROM previews p WHERE p.asset_id=e.asset_id AND p.status='ready')
 AND EXISTS(SELECT 1 FROM file_locations l WHERE l.asset_id=e.asset_id)
 AND NOT EXISTS(SELECT 1 FROM asset_animals a WHERE a.asset_id=e.asset_id AND a.model_identity=?3 AND a.preprocess_version=?4)";

fn counts(connection: &Connection) -> Result<AnimalCounts, DbError> {
    let animal = |condition: &str| -> Result<u64, DbError> {
        Ok(connection.query_row(&format!("SELECT COUNT(*) FROM asset_animals WHERE model_identity=?1 AND preprocess_version=?2 {condition}"),
            params![ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION], |r| r.get(0))?)
    };
    let scene = |condition: &str| -> Result<u64, DbError> {
        Ok(connection.query_row(&format!("SELECT COUNT(*) FROM asset_embeddings WHERE model_identity=?1 AND preprocess_version=?2 AND {condition}"),
            params![SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION], |r| r.get(0))?)
    };
    Ok(AnimalCounts {
        detected: animal("")?,
        with_animals: animal("AND animal_count>0")?,
        pending: connection.query_row("SELECT COUNT(*) FROM jobs WHERE kind='animal_detection' AND state IN ('queued','running')", [], |r| r.get(0))?,
        candidates: scene("animal_candidate=1")?,
        unknown: scene("animal_candidate IS NULL")?,
        missing: connection.query_row(&format!("SELECT COUNT(*) FROM ({MISSING})"), params![SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION, ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION], |r| r.get(0))?,
    })
}

impl crate::PooledReader {
    pub fn animal_counts(&self) -> Result<AnimalCounts, DbError> {
        counts(self)
    }
    pub fn animal_pack_enabled(&self) -> Result<bool, DbError> {
        animal_pack_enabled(self)
    }
    pub fn animal_pack_installation(&self) -> Result<Option<AnimalInstallation>, DbError> {
        animal_installation(self)
    }
}

impl Database {
    pub fn animal_pack_installation(&self) -> Result<Option<AnimalInstallation>, DbError> {
        animal_installation(&self.connection)
    }

    /// Record the verified installation, or forget it with `None`.
    pub fn set_animal_pack_installation(
        &mut self,
        installation: Option<&AnimalInstallation>,
    ) -> Result<(), DbError> {
        match installation {
            Some(installation) => {
                self.connection.execute(
                    "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE \
                     SET value = excluded.value, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                    params![INSTALLATION_KEY, serde_json::to_string(installation)?],
                )?;
            }
            None => {
                self.connection
                    .execute("DELETE FROM settings WHERE key = ?1", [INSTALLATION_KEY])?;
            }
        }
        Ok(())
    }

    /// **Remove** (plan §6.7): turn the pack off, cancel its queued jobs,
    /// delete every animal result, forget the installation, and re-project
    /// the affected images. Files on disk are the caller's to delete.
    pub fn remove_animal_pack(&mut self) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let assets: BTreeSet<String> = {
            let mut statement =
                transaction.prepare("SELECT DISTINCT asset_id FROM asset_animals")?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        transaction.execute(
            "UPDATE jobs SET state = 'cancelled', \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE kind = ?1 AND state = 'queued'",
            [JobKind::AnimalDetection.as_str()],
        )?;
        transaction.execute("DELETE FROM asset_animals", [])?;
        transaction.execute(
            "DELETE FROM settings WHERE key IN (?1, ?2)",
            params![ENABLED_KEY, INSTALLATION_KEY],
        )?;
        if !assets.is_empty() {
            mark_dirty(&transaction, &assets)?;
            enqueue_drain(&transaction)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn animal_counts(&self) -> Result<AnimalCounts, DbError> {
        counts(&self.connection)
    }
    pub fn animal_pack_enabled(&self) -> Result<bool, DbError> {
        animal_pack_enabled(&self.connection)
    }
    pub fn has_animals(&self, asset: Uuid) -> Result<bool, DbError> {
        detected(&self.connection, &asset.to_string())
    }

    /// Fill at most one batch without scheduling inference.
    pub fn fill_animal_candidates(&mut self, batch: usize) -> Result<u64, DbError> {
        let limit = i64::try_from(batch).unwrap_or(i64::MAX);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows: Vec<(String, Vec<u8>)> = {
            let mut statement = transaction.prepare("SELECT asset_id, vector FROM asset_embeddings WHERE model_identity=?1 AND preprocess_version=?2 AND animal_candidate IS NULL ORDER BY asset_id LIMIT ?3")?;
            statement
                .query_map(
                    params![SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION, limit],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
                .collect::<Result<_, _>>()?
        };
        for (asset, bytes) in &rows {
            fill_one(&transaction, asset, bytes)?;
        }
        transaction.commit()?;
        Ok(rows.len() as u64)
    }

    /// Backfill candidate flags, then queue previewed candidates with retained locations.
    pub fn queue_missing_animals(&mut self, origin: JobOrigin) -> Result<u64, DbError> {
        while self.fill_animal_candidates(2000)? > 0 {}
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let assets: Vec<String> = {
            let mut statement = transaction.prepare(&format!("{MISSING} ORDER BY e.asset_id"))?;
            statement
                .query_map(
                    params![
                        SCENE_MODEL_IDENTITY,
                        VISION_PREPROCESS_VERSION,
                        ANIMAL_MODEL_IDENTITY,
                        ANIMAL_PREPROCESS_VERSION
                    ],
                    |r| r.get(0),
                )?
                .collect::<Result<_, _>>()?
        };
        let mut queued = 0;
        for asset in assets {
            if enqueue(&transaction, &asset, origin)? {
                queued += 1;
            }
        }
        transaction.commit()?;
        Ok(queued)
    }

    /// Queue chosen candidates, computing any unknown flags in the same transaction.
    pub fn request_animals(
        &mut self,
        ids: &[Uuid],
        origin: JobOrigin,
    ) -> Result<AnimalRequest, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut result = AnimalRequest::default();
        for id in ids.iter().collect::<BTreeSet<_>>() {
            let asset = id.to_string();
            if detected(&transaction, &asset)? {
                result.already += 1;
                continue;
            }
            let row: Option<(Option<bool>, Vec<u8>)> = transaction.query_row("SELECT animal_candidate, vector FROM asset_embeddings WHERE asset_id=?1 AND model_identity=?2 AND preprocess_version=?3",
                params![asset, SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let candidate = match row {
                Some((Some(flag), _)) => flag,
                Some((None, bytes)) => fill_one(&transaction, &asset, &bytes)?,
                None => false,
            };
            if !candidate {
                result.not_candidates += 1;
                continue;
            }
            let preview: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM previews WHERE asset_id=?1 AND status='ready')",
                [&asset],
                |r| r.get(0),
            )?;
            if !preview {
                continue;
            }
            if enqueue(&transaction, &asset, origin)? {
                result.queued += 1;
            } else {
                result.already += 1;
            }
        }
        transaction.commit()?;
        Ok(result)
    }

    /// Replace the current model result and refresh the projection atomically.
    pub fn record_animals(
        &mut self,
        asset_id: Uuid,
        animals: &NewAnimals<'_>,
    ) -> Result<(), DbError> {
        let duration = i64::try_from(animals.duration_ms)
            .map_err(|_| DbError::InvalidStoredValue("asset_animals.duration_ms"))?;
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM content_assets WHERE id=?1)",
            [&asset],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(DbError::UnknownAsset);
        }
        transaction.execute("INSERT INTO asset_animals(asset_id, model_identity, preprocess_version, detections_json, animal_count, preview_sha256, duration_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)
            ON CONFLICT(asset_id, model_identity, preprocess_version) DO UPDATE SET detections_json=excluded.detections_json, animal_count=excluded.animal_count, preview_sha256=excluded.preview_sha256, duration_ms=excluded.duration_ms, completed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",
            params![asset, ANIMAL_MODEL_IDENTITY, ANIMAL_PREPROCESS_VERSION, serde_json::to_string(animals.detections)?, animals.detections.len() as i64, animals.preview_sha256, duration])?;
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }

    /// Change tag visibility, retaining results and scheduling only projection work.
    pub fn set_animal_pack_enabled(&mut self, enabled: bool) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if animal_pack_enabled(&transaction)? != enabled {
            transaction.execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",
                params![ENABLED_KEY, if enabled { "true" } else { "false" }])?;
            let assets: BTreeSet<String> = {
                let mut statement =
                    transaction.prepare("SELECT DISTINCT asset_id FROM asset_animals")?;
                statement
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
            };
            if !assets.is_empty() {
                mark_dirty(&transaction, &assets)?;
                enqueue_drain(&transaction)?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{key, register};
    use crate::{EmbeddingModel, NewEmbedding, ReadPool, ReadPoolOptions, TagEdits};
    fn library() -> (Database, Uuid, Uuid) {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.ARW", 1, 0);
        let second = register(&mut db, source, "b.ARW", 2, 0);
        (db, first, second)
    }

    fn ready_preview(db: &Database, asset: Uuid) {
        db.connection
            .execute(
                "INSERT INTO previews(asset_id, generator_version, status, origin, preview_path, \
                 preview_sha256, thumbnail_path, thumbnail_sha256) \
                 VALUES (?1, 'test', 'ready', 'embedded', 'p.webp', ?2, 't.webp', ?2)",
                rusqlite::params![asset.to_string(), "a".repeat(64)],
            )
            .unwrap();
    }

    fn unrelated() -> Vec<f32> {
        let mut vector = vec![0.0; mochi_core::vision::VISION_EMBEDDING_DIMS];
        vector[0] = 1.0;
        assert!(!animal_candidate(&vector));
        vector
    }

    fn ai_tags(db: &mut Database, asset: Uuid) -> Vec<String> {
        while db.drain_projection_dirty(10).unwrap() > 0 {}
        let mut statement = db
            .connection
            .prepare(
                "SELECT k.normalized FROM asset_keywords a JOIN keywords k ON k.id = a.keyword_id \
                 WHERE a.asset_id = ?1 AND a.origin = 'loupe_ai' ORDER BY k.normalized",
            )
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn cat() -> Vec<f32> {
        let bytes = include_bytes!("../../mochi-core/src/scene/animal-trigger-v2.f32"); // row 4: "a photo of a cat."
        let dims = mochi_core::vision::VISION_EMBEDDING_DIMS;
        bytes[4 * dims * 4..5 * dims * 4]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect()
    }
    fn scene(db: &mut Database, asset: Uuid, vector: &[f32]) {
        db.record_embedding(
            asset,
            &NewEmbedding {
                model: EmbeddingModel {
                    identity: SCENE_MODEL_IDENTITY,
                    preprocess_version: VISION_PREPROCESS_VERSION,
                },
                vector,
                preview_sha256: None,
                duration_ms: 1,
            },
        )
        .unwrap();
    }
    fn installation() -> AnimalInstallation {
        AnimalInstallation {
            detector: "detector.onnx".into(),
            classifier: "bioclip2-image.onnx".into(),
            species_names: "species-v1.json".into(),
            species_vectors: "species-v1.f16".into(),
        }
    }
    fn store(db: &mut Database, asset: Uuid, tags: &[&str]) {
        let detection = AnimalDetection {
            bbox: [0.1, 0.2, 0.7, 0.8],
            confidence: 0.9,
            species: vec![],
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        };
        db.record_animals(
            asset,
            &NewAnimals {
                detections: &[detection],
                preview_sha256: Some(&"a".repeat(64)),
                duration_ms: 23,
            },
        )
        .unwrap();
    }
    fn flag(db: &Database, asset: Uuid) -> Option<bool> {
        db.connection
            .query_row(
                "SELECT animal_candidate FROM asset_embeddings WHERE asset_id=?1",
                [asset.to_string()],
                |r| r.get(0),
            )
            .unwrap()
    }
    fn clear_flags(db: &Database) {
        db.connection
            .execute("UPDATE asset_embeddings SET animal_candidate=NULL", [])
            .unwrap();
    }

    #[test]
    fn trigger_v2_migration_clears_candidate_flags_and_keeps_results() {
        let (mut db, first, _) = library();
        scene(&mut db, first, &cat());
        assert_eq!(flag(&db, first), Some(true));
        db.connection
            .execute_batch("DELETE FROM schema_migrations WHERE version>=21;")
            .unwrap();
        let mut db = Database::from_connection(db.connection).unwrap();
        assert_eq!(flag(&db, first), None);
        assert_eq!(db.fill_animal_candidates(10).unwrap(), 1);
        assert_eq!(flag(&db, first), Some(true));
    }

    #[test]
    fn migration_preserves_all_job_columns_rowids_and_indexes() {
        let (mut db, first, _) = library();
        scene(&mut db, first, &cat());
        db.connection.execute_batch(
            "DROP INDEX content_assets_kind_discovered;
             DROP INDEX content_assets_kind_taken;
             ALTER TABLE content_assets DROP COLUMN taken_at;
             ALTER TABLE content_assets DROP COLUMN media_kind;
             DROP TABLE asset_animals;
             ALTER TABLE asset_embeddings DROP COLUMN animal_candidate;
             DELETE FROM schema_migrations WHERE version>=18;
             INSERT INTO jobs(rowid,id,kind,idempotency_key,payload_json,state,attempts,available_at,
                 lease_expires_at,lease_token,created_at,updated_at,last_error,origin,progress_bytes)
             VALUES (987,'kept','vision_embedding','kept','{}','running',2,11,22,'token','created','updated','error','user',33);"
        ).unwrap();
        let snapshot = |connection: &Connection, sql: &str| {
            let mut statement = connection.prepare(sql).unwrap();
            let columns = statement.column_count();
            statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i))
                        .collect::<Result<Vec<_>, _>>()
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let rows = snapshot(&db.connection, "SELECT rowid,* FROM jobs ORDER BY rowid");
        let indexes = snapshot(
            &db.connection,
            "SELECT name,sql FROM sqlite_master WHERE type='index' AND tbl_name='jobs' ORDER BY name",
        );
        let db = Database::from_connection(db.connection).unwrap();
        assert_eq!(
            snapshot(&db.connection, "SELECT rowid,* FROM jobs ORDER BY rowid"),
            rows
        );
        assert_eq!(
            snapshot(
                &db.connection,
                "SELECT name,sql FROM sqlite_master WHERE type='index' AND tbl_name='jobs' ORDER BY name"
            ),
            indexes
        );
        assert_eq!(flag(&db, first), None);
        db.connection.execute("INSERT INTO jobs(id,kind,idempotency_key,payload_json,available_at) VALUES ('animal','animal_detection','animal','{}',0)", []).unwrap();
    }

    #[test]
    fn result_tags_union_preserves_first_seen_order_and_failed_writes_roll_back() {
        let (mut db, first, _) = library();
        db.set_animal_pack_enabled(true).unwrap();
        let detection = |tags: &[&str]| AnimalDetection {
            bbox: [0.0, 0.0, 1.0, 1.0],
            confidence: 0.9,
            species: vec![],
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        };
        let detections = [
            detection(&["cat", "mammal"]),
            detection(&["bird", "mammal", "cat"]),
        ];
        db.record_animals(
            first,
            &NewAnimals {
                detections: &detections,
                preview_sha256: None,
                duration_ms: 1,
            },
        )
        .unwrap();
        assert_eq!(
            animal_tags_for(&db.connection, &first.to_string()).unwrap(),
            vec!["cat", "mammal", "bird"]
        );
        assert!(
            db.record_animals(
                first,
                &NewAnimals {
                    detections: &[],
                    preview_sha256: Some("bad"),
                    duration_ms: 1
                }
            )
            .is_err()
        );
        assert_eq!(
            animal_tags_for(&db.connection, &first.to_string()).unwrap(),
            vec!["cat", "mammal", "bird"]
        );
        let count: i64 = db
            .connection
            .query_row("SELECT animal_count FROM asset_animals", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn candidate_flags_and_automatic_jobs_follow_installation_and_switch() {
        let (mut db, first, second) = library();
        scene(&mut db, first, &cat());
        assert_eq!(flag(&db, first), Some(true));
        assert_eq!(db.animal_counts().unwrap().pending, 0);
        db.set_animal_pack_installation(Some(&installation()))
            .unwrap();
        scene(&mut db, first, &cat());
        assert_eq!(db.animal_counts().unwrap().pending, 0);
        db.set_animal_pack_enabled(true).unwrap();
        assert_eq!(db.animal_counts().unwrap().pending, 0);
        scene(&mut db, second, &unrelated());
        assert_eq!(flag(&db, second), Some(false));
        scene(&mut db, first, &cat());
        scene(&mut db, first, &cat());
        assert_eq!(db.animal_counts().unwrap().pending, 1);
        let (payload, origin, key): (String,String,String) = db.connection.query_row(
            "SELECT payload_json,origin,idempotency_key FROM jobs WHERE kind='animal_detection'",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(animal_job_from_payload(&payload).unwrap(), first);
        assert_eq!(origin, "automatic");
        assert_eq!(
            key,
            format!("animal_detection:{first}:{ANIMAL_MODEL_IDENTITY}:{ANIMAL_PREPROCESS_VERSION}")
        );
        assert!(animal_job_from_payload("{}").is_err());
        assert!(animal_job_from_payload(r#"{"asset_id":"bad"}"#).is_err());
        assert!(
            animal_job_from_payload(&format!(r#"{{"asset_id":"{first}","extra":1}}"#)).is_err()
        );
        store(&mut db, second, &[]);
        scene(&mut db, second, &cat());
        assert_eq!(
            db.animal_counts().unwrap().pending,
            1,
            "stored result prevents automatic work"
        );
        db.set_animal_pack_installation(None).unwrap();
        db.connection
            .execute("DELETE FROM jobs WHERE kind='animal_detection'", [])
            .unwrap();
        scene(&mut db, first, &cat());
        assert_eq!(
            db.animal_counts().unwrap().pending,
            0,
            "enabled without installation"
        );
    }

    #[test]
    fn backfill_is_bounded_and_queue_missing_is_idempotent_and_retries_finished_jobs() {
        let (mut db, first, second) = library();
        scene(&mut db, first, &cat());
        scene(&mut db, second, &unrelated());
        clear_flags(&db);
        assert_eq!(db.animal_counts().unwrap().unknown, 2);
        assert_eq!(db.fill_animal_candidates(0).unwrap(), 0);
        assert_eq!(db.fill_animal_candidates(1).unwrap(), 1);
        assert_eq!(db.fill_animal_candidates(1).unwrap(), 1);
        assert_eq!(db.fill_animal_candidates(1).unwrap(), 0);
        assert_eq!(flag(&db, first), Some(true));
        assert_eq!(flag(&db, second), Some(false));
        ready_preview(&db, first);
        ready_preview(&db, second);
        clear_flags(&db);
        assert_eq!(db.queue_missing_animals(JobOrigin::User).unwrap(), 1);
        assert_eq!(
            db.animal_counts().unwrap(),
            AnimalCounts {
                detected: 0,
                with_animals: 0,
                pending: 1,
                candidates: 1,
                missing: 1,
                unknown: 0
            }
        );
        assert_eq!(db.queue_missing_animals(JobOrigin::Automatic).unwrap(), 0);
        db.connection
            .execute(
                "UPDATE jobs SET state='running' WHERE kind='animal_detection'",
                [],
            )
            .unwrap();
        assert_eq!(db.queue_missing_animals(JobOrigin::User).unwrap(), 0);
        for state in ["failed", "completed", "cancelled"] {
            db.connection.execute("UPDATE jobs SET state=?1, attempts=3, available_at=99, lease_token='old', lease_expires_at=55, last_error='old' WHERE kind='animal_detection'", [state]).unwrap();
            assert_eq!(db.queue_missing_animals(JobOrigin::Automatic).unwrap(), 1);
            let reset: (String,i64,i64,Option<String>,Option<i64>,Option<String>,String) = db.connection.query_row(
                "SELECT state,attempts,available_at,lease_token,lease_expires_at,last_error,origin FROM jobs WHERE kind='animal_detection'",
                [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap();
            assert_eq!(
                reset,
                ("queued".into(), 0, 0, None, None, None, "automatic".into())
            );
        }
        store(&mut db, first, &["cat"]);
        assert_eq!(db.queue_missing_animals(JobOrigin::User).unwrap(), 0);
        assert_eq!(db.animal_counts().unwrap().missing, 0);
    }

    #[test]
    fn missing_requires_preview_and_retained_location() {
        let (mut db, first, second) = library();
        scene(&mut db, first, &cat());
        scene(&mut db, second, &cat());
        ready_preview(&db, second);
        db.connection
            .execute(
                "DELETE FROM file_locations WHERE asset_id=?1",
                [second.to_string()],
            )
            .unwrap();
        assert_eq!(db.animal_counts().unwrap().missing, 0);
        assert_eq!(db.queue_missing_animals(JobOrigin::User).unwrap(), 0);
    }

    #[test]
    fn requests_count_unique_results_candidates_and_existing_jobs() {
        let (mut db, first, second) = library();
        scene(&mut db, first, &cat());
        scene(&mut db, second, &unrelated());
        clear_flags(&db);
        assert_eq!(
            db.request_animals(&[first, second, first], JobOrigin::User)
                .unwrap(),
            AnimalRequest {
                queued: 0,
                already: 0,
                not_candidates: 1
            }
        );
        assert_eq!(db.animal_counts().unwrap().unknown, 0);
        ready_preview(&db, first);
        assert_eq!(
            db.request_animals(&[first, second, first, Uuid::new_v4()], JobOrigin::User)
                .unwrap(),
            AnimalRequest {
                queued: 1,
                already: 0,
                not_candidates: 2
            }
        );
        assert_eq!(
            db.request_animals(&[first], JobOrigin::User)
                .unwrap()
                .already,
            1
        );
        store(&mut db, second, &[]);
        assert_eq!(
            db.request_animals(&[second], JobOrigin::User)
                .unwrap()
                .already,
            1
        );
    }

    #[test]
    fn results_project_only_when_enabled_and_edits_survive_replacement() {
        let (mut db, first, second) = library();
        store(&mut db, first, &["cat", "mammal", "cat"]);
        assert!(db.has_animals(first).unwrap());
        assert!(!db.animal_pack_enabled().unwrap());
        assert!(ai_tags(&mut db, first).is_empty());
        assert!(db.search_assets("cat", None, 10).unwrap().is_empty());
        db.set_animal_pack_enabled(true).unwrap();
        assert_eq!(
            animal_tags_for(&db.connection, &first.to_string()).unwrap(),
            vec!["cat", "mammal"]
        );
        assert_eq!(ai_tags(&mut db, first), vec!["cat", "mammal"]);
        assert_eq!(db.search_assets("cat", None, 10).unwrap().len(), 1);
        store(&mut db, second, &["bird"]);
        assert_eq!(db.search_assets("bird", None, 10).unwrap().len(), 1);
        db.edit_asset_tags(
            first,
            &TagEdits {
                remove: vec!["cat".into()],
                add: vec!["pet".into()],
                ..Default::default()
            },
        )
        .unwrap();
        store(&mut db, first, &["cat", "mammal"]);
        assert_eq!(ai_tags(&mut db, first), vec!["mammal"]);
        assert_eq!(db.search_assets("pet", None, 10).unwrap().len(), 1);
        db.set_animal_pack_enabled(false).unwrap();
        assert!(ai_tags(&mut db, first).is_empty());
        assert!(db.search_assets("bird", None, 10).unwrap().is_empty());
        db.set_animal_pack_enabled(true).unwrap();
        assert_eq!(ai_tags(&mut db, first), vec!["mammal"]);
        assert_eq!(db.animal_counts().unwrap().detected, 2);
        assert_eq!(db.animal_counts().unwrap().with_animals, 2);
        db.record_animals(
            second,
            &NewAnimals {
                detections: &[],
                preview_sha256: None,
                duration_ms: 0,
            },
        )
        .unwrap();
        assert!(db.has_animals(second).unwrap());
        assert_eq!(db.animal_counts().unwrap().with_animals, 1);
        assert!(db.search_assets("bird", None, 10).unwrap().is_empty());
        assert!(matches!(
            db.record_animals(
                Uuid::new_v4(),
                &NewAnimals {
                    detections: &[],
                    preview_sha256: None,
                    duration_ms: 0
                }
            ),
            Err(DbError::UnknownAsset)
        ));
        assert!(matches!(
            db.record_animals(
                first,
                &NewAnimals {
                    detections: &[],
                    preview_sha256: None,
                    duration_ms: u64::MAX
                }
            ),
            Err(DbError::InvalidStoredValue(_))
        ));
    }

    #[test]
    fn removal_cancels_only_queued_jobs_and_keeps_candidates_and_scene_results() {
        let (mut db, first, second) = library();
        for asset in [first, second] {
            scene(&mut db, asset, &cat());
            ready_preview(&db, asset);
        }
        db.queue_missing_animals(JobOrigin::User).unwrap();
        db.connection.execute("UPDATE jobs SET state='running' WHERE kind='animal_detection' AND json_extract(payload_json,'$.asset_id')=?1", [second.to_string()]).unwrap();
        db.set_animal_pack_installation(Some(&installation()))
            .unwrap();
        db.set_animal_pack_enabled(true).unwrap();
        store(&mut db, first, &["cat"]);
        db.remove_animal_pack().unwrap();
        assert_eq!(db.animal_pack_installation().unwrap(), None);
        assert!(!db.animal_pack_enabled().unwrap());
        assert!(!db.has_animals(first).unwrap());
        assert!(ai_tags(&mut db, first).is_empty());
        assert_eq!(db.animal_counts().unwrap().candidates, 2);
        assert_eq!(db.animal_counts().unwrap().pending, 1);
        let cancelled: u64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind='animal_detection' AND state='cancelled'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cancelled, 1);
        store(&mut db, first, &["cat"]);
        db.remove_scene_pack().unwrap();
        assert!(db.has_animals(first).unwrap());
    }

    #[test]
    fn pooled_settings_and_counts_match_writer_and_installation_is_strict() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        assert_eq!(db.animal_pack_installation().unwrap(), None);
        db.set_animal_pack_installation(Some(&installation()))
            .unwrap();
        db.set_animal_pack_enabled(true).unwrap();
        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let reader = pool.get().unwrap();
        assert_eq!(
            reader.animal_pack_installation().unwrap(),
            Some(installation())
        );
        assert!(reader.animal_pack_enabled().unwrap());
        assert_eq!(reader.animal_counts().unwrap(), db.animal_counts().unwrap());
        db.set_animal_pack_installation(None).unwrap();
        assert_eq!(reader.animal_pack_installation().unwrap(), None);
        db.connection
            .execute(
                "INSERT INTO settings(key,value) VALUES ('animal_pack_installation', '{}')",
                [],
            )
            .unwrap();
        assert!(matches!(
            reader.animal_pack_installation(),
            Err(DbError::InvalidStoredValue(_))
        ));
        let mut json = serde_json::to_value(installation()).unwrap();
        json["extra"] = true.into();
        assert!(serde_json::from_value::<AnimalInstallation>(json).is_err());
    }
}
