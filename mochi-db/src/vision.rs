//! Scene-pack image embeddings (plan §6.7, ADR 0029): the `vision_embedding`
//! job queue and the `asset_embeddings` store. Tags are derived from stored
//! embeddings when the projection is built.

use std::collections::BTreeSet;

use half::f16;
use mochi_core::JobKind;
use mochi_core::plugins::AURORA;
use mochi_core::scene::scene_tags;
use mochi_core::vision::{SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::annotations::refresh;
use crate::projection_queue::{enqueue_drain, mark_dirty};
use crate::{Database, DbError, JobOrigin};

/// Settings key of the scene pack's switch. Off unless set.
const ENABLED_KEY: &str = "scene_pack_enabled";
/// Settings key of the verified scene-pack installation.
const INSTALLATION_KEY: &str = "scene_pack_installation";

/// The scene pack's files as set up and verified. Paths are relative: the
/// model to the models folder, the runtime directory to the cache root, so
/// both survive a folder move.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneInstallation {
    pub model_artifact: String,
    pub model_file: String,
    pub runtime_artifact: String,
    pub runtime_dir: String,
    /// The ONNX Runtime library's file name inside `runtime_dir`.
    pub library: String,
    /// Every installed runtime file and its SHA-256, re-checked at launch.
    /// When it was recorded is the settings row's UTC `updated_at`.
    pub runtime_files: Vec<(String, String)>,
}

/// How far the scene pack has got through the library.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SceneCounts {
    /// Images with an embedding for this build's scene model.
    pub embedded: u64,
    /// Queued or running embedding jobs.
    pub pending: u64,
    /// Previewed images with a retained location and no embedding.
    pub missing: u64,
}

/// What asking for scene tags on chosen images did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SceneRequest {
    /// Embedding jobs queued.
    pub queued: u64,
    /// Images with an embedding, or a queued or running job, already.
    pub already: u64,
}

/// The stored payload of `vision_embedding` jobs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    asset_id: String,
}

pub fn vision_job_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.asset_id)?)
}

/// Which embeddings a job or lookup means: one model and one preprocessing
/// version. Either changing makes every stored embedding stale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmbeddingModel<'a> {
    pub identity: &'a str,
    pub preprocess_version: u32,
}

/// One embedding to store.
#[derive(Clone, Copy, Debug)]
pub struct NewEmbedding<'a> {
    pub model: EmbeddingModel<'a>,
    pub vector: &'a [f32],
    pub preview_sha256: Option<&'a str>,
    pub duration_ms: u64,
}

fn job_key(asset: &str, model: EmbeddingModel<'_>) -> String {
    format!(
        "{}:{asset}:{}:{}",
        JobKind::VisionEmbedding.as_str(),
        model.identity,
        model.preprocess_version
    )
}

/// Queue one asset. Returns whether a job was queued; a queued or running
/// job is kept, a finished one is queued again.
fn enqueue(
    connection: &Connection,
    asset: &str,
    model: EmbeddingModel<'_>,
    origin: JobOrigin,
) -> Result<bool, DbError> {
    let key = job_key(asset, model);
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
                    JobKind::VisionEmbedding.as_str(),
                    key,
                    serde_json::to_string(&payload)?,
                    origin
                ],
            )?;
            Ok(true)
        }
    }
}

fn encode(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| f16::from_f32(*value).to_le_bytes())
        .collect()
}

pub(crate) fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(2)
        .map(|pair| f16::from_le_bytes([pair[0], pair[1]]).to_f32())
        .collect()
}

fn embedded(
    connection: &Connection,
    asset: &str,
    model: EmbeddingModel<'_>,
) -> Result<bool, DbError> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM asset_embeddings WHERE asset_id = ?1 \
         AND model_identity = ?2 AND preprocess_version = ?3)",
        params![asset, model.identity, model.preprocess_version],
        |row| row.get(0),
    )?)
}

/// This build's scene model.
const SCENE_MODEL: EmbeddingModel<'static> = EmbeddingModel {
    identity: SCENE_MODEL_IDENTITY,
    preprocess_version: VISION_PREPROCESS_VERSION,
};

/// A preview became ready: while the scene pack is installed and on, queue
/// its embedding so new images get scene tags without a button.
pub(crate) fn queue_for_new_preview(connection: &Connection, asset: &str) -> Result<(), DbError> {
    let installed: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM settings WHERE key = ?1)",
        [INSTALLATION_KEY],
        |row| row.get(0),
    )?;
    if installed && scene_pack_enabled(connection)? && !embedded(connection, asset, SCENE_MODEL)? {
        enqueue(connection, asset, SCENE_MODEL, JobOrigin::Automatic)?;
    }
    Ok(())
}

pub(crate) fn scene_pack_enabled(connection: &Connection) -> Result<bool, DbError> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [ENABLED_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.as_deref() == Some("true"))
}

/// Whether the scene pack is on and has an embedding of this asset for this
/// build's scene model, so the vision packs, not the description model,
/// supply its tags.
pub(crate) fn scene_pack_tags_asset(connection: &Connection, asset: &str) -> Result<bool, DbError> {
    Ok(scene_pack_enabled(connection)? && embedded(connection, asset, SCENE_MODEL)?)
}

/// The scene tags of an asset's embedding for this build's scene model, or
/// none while the scene pack is off.
pub(crate) fn scene_tags_for(
    connection: &Connection,
    asset: &str,
) -> Result<Vec<&'static str>, DbError> {
    if !scene_pack_enabled(connection)? {
        return Ok(Vec::new());
    }
    let bytes: Option<Vec<u8>> = connection
        .query_row(
            "SELECT vector FROM asset_embeddings WHERE asset_id = ?1 \
             AND model_identity = ?2 AND preprocess_version = ?3",
            params![asset, SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION],
            |row| row.get(0),
        )
        .optional()?;
    Ok(bytes.map_or_else(Vec::new, |bytes| scene_tags(&decode(&bytes))))
}

pub(crate) fn scene_installation(
    connection: &Connection,
) -> Result<Option<SceneInstallation>, DbError> {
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
                .map_err(|_| DbError::InvalidStoredValue("settings.scene_pack_installation"))
        })
        .transpose()
}

fn counts(connection: &Connection, model: EmbeddingModel<'_>) -> Result<SceneCounts, DbError> {
    let count = |sql: &str| -> Result<u64, DbError> {
        let value: i64 = connection.query_row(
            sql,
            params![model.identity, model.preprocess_version],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(value).unwrap_or(0))
    };
    Ok(SceneCounts {
        embedded: count(
            "SELECT COUNT(*) FROM asset_embeddings \
             WHERE model_identity = ?1 AND preprocess_version = ?2",
        )?,
        pending: {
            let value: i64 = connection.query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = ?1 AND state IN ('queued', 'running')",
                [JobKind::VisionEmbedding.as_str()],
                |row| row.get(0),
            )?;
            u64::try_from(value).unwrap_or(0)
        },
        missing: count(
            "SELECT COUNT(DISTINCT p.asset_id) FROM previews p WHERE p.status = 'ready' \
             AND EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = p.asset_id) \
             AND NOT EXISTS (SELECT 1 FROM asset_embeddings e WHERE e.asset_id = p.asset_id \
                 AND e.model_identity = ?1 AND e.preprocess_version = ?2)",
        )?,
    })
}

impl crate::PooledReader {
    pub fn scene_pack_installation(&self) -> Result<Option<SceneInstallation>, DbError> {
        scene_installation(self)
    }

    pub fn scene_pack_enabled(&self) -> Result<bool, DbError> {
        scene_pack_enabled(self)
    }

    pub fn scene_counts(&self, model: EmbeddingModel<'_>) -> Result<SceneCounts, DbError> {
        counts(self, model)
    }
}

impl Database {
    pub fn scene_pack_installation(&self) -> Result<Option<SceneInstallation>, DbError> {
        scene_installation(&self.connection)
    }

    /// Record the verified installation, or forget it with `None`.
    pub fn set_scene_pack_installation(
        &mut self,
        installation: Option<&SceneInstallation>,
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

    pub fn scene_counts(&self, model: EmbeddingModel<'_>) -> Result<SceneCounts, DbError> {
        counts(&self.connection, model)
    }

    /// **Remove** (plan §6.7): turn the pack off, cancel its queued jobs,
    /// delete every scene embedding, forget the installation, and re-project
    /// the affected images. Files on disk are the caller's to delete.
    /// Animal results are retained; animal jobs need the scene pack's runtime.
    pub fn remove_scene_pack(&mut self) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let assets: BTreeSet<String> = {
            let mut statement =
                transaction.prepare("SELECT DISTINCT asset_id FROM asset_embeddings")?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        transaction.execute(
            "UPDATE jobs SET state = 'cancelled', \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE kind = ?1 AND state = 'queued'",
            [JobKind::VisionEmbedding.as_str()],
        )?;
        transaction.execute("DELETE FROM asset_embeddings", [])?;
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

    /// Queue an embedding for every asset that has a ready preview, a
    /// retained location, and no embedding for `model`. Returns how many
    /// jobs were queued.
    pub fn queue_missing_embeddings(
        &mut self,
        model: EmbeddingModel<'_>,
        origin: JobOrigin,
    ) -> Result<u64, DbError> {
        let transaction = self.connection.transaction()?;
        let assets: Vec<String> = {
            let mut statement = transaction.prepare(
                "SELECT DISTINCT p.asset_id FROM previews p \
                 WHERE p.status = 'ready' \
                 AND EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = p.asset_id) \
                 AND NOT EXISTS (SELECT 1 FROM asset_embeddings e WHERE e.asset_id = p.asset_id \
                     AND e.model_identity = ?1 AND e.preprocess_version = ?2) \
                 ORDER BY p.asset_id",
            )?;
            statement
                .query_map(params![model.identity, model.preprocess_version], |row| {
                    row.get(0)
                })?
                .collect::<Result<_, _>>()?
        };
        let mut queued = 0;
        for asset in &assets {
            if enqueue(&transaction, asset, model, origin)? {
                queued += 1;
            }
        }
        transaction.commit()?;
        Ok(queued)
    }

    /// Queue embeddings for chosen images (**Analyze**). Images without a
    /// ready preview are skipped: their embedding is queued when the preview
    /// is made.
    pub fn request_embeddings(
        &mut self,
        asset_ids: &[Uuid],
        model: EmbeddingModel<'_>,
        origin: JobOrigin,
    ) -> Result<SceneRequest, DbError> {
        let transaction = self.connection.transaction()?;
        let mut request = SceneRequest::default();
        let mut seen = BTreeSet::new();
        for asset_id in asset_ids {
            if !seen.insert(*asset_id) {
                continue;
            }
            let asset = asset_id.to_string();
            if embedded(&transaction, &asset, model)? {
                request.already += 1;
                continue;
            }
            let previewed: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM previews WHERE asset_id = ?1 AND status = 'ready')",
                [&asset],
                |row| row.get(0),
            )?;
            if !previewed {
                continue;
            }
            if enqueue(&transaction, &asset, model, origin)? {
                request.queued += 1;
            } else {
                request.already += 1;
            }
        }
        transaction.commit()?;
        Ok(request)
    }

    pub fn has_embedding(
        &self,
        asset_id: Uuid,
        model: EmbeddingModel<'_>,
    ) -> Result<bool, DbError> {
        embedded(&self.connection, &asset_id.to_string(), model)
    }

    /// Store an embedding as half-precision floats, replacing any earlier one
    /// for the same model.
    pub fn record_embedding(
        &mut self,
        asset_id: Uuid,
        embedding: &NewEmbedding<'_>,
    ) -> Result<(), DbError> {
        if embedding.vector.is_empty() || embedding.vector.iter().any(|v| !v.is_finite()) {
            return Err(DbError::InvalidStoredValue("asset_embeddings.vector"));
        }
        let duration_ms = i64::try_from(embedding.duration_ms)
            .map_err(|_| DbError::InvalidStoredValue("asset_embeddings.duration_ms"))?;
        let asset = asset_id.to_string();
        let transaction = self.connection.transaction()?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM content_assets WHERE id = ?1)",
            [&asset],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(DbError::UnknownAsset);
        }
        transaction.execute(
            "INSERT INTO asset_embeddings(asset_id, model_identity, preprocess_version, vector, \
             preview_sha256, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(asset_id, model_identity, preprocess_version) DO UPDATE SET \
             vector = excluded.vector, preview_sha256 = excluded.preview_sha256, \
             duration_ms = excluded.duration_ms, \
             completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                asset,
                embedding.model.identity,
                embedding.model.preprocess_version,
                encode(embedding.vector),
                embedding.preview_sha256,
                duration_ms
            ],
        )?;
        if embedding.model == SCENE_MODEL {
            crate::animals::after_embedding(&transaction, &asset, embedding.vector)?;
        }
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn scene_pack_enabled(&self) -> Result<bool, DbError> {
        scene_pack_enabled(&self.connection)
    }

    /// Turn the scene pack's tags on or off. Images with an embedding, and
    /// images whose aurora plugin tags it replaces, are re-projected; nothing
    /// is queued or computed.
    pub fn set_scene_pack_enabled(&mut self, enabled: bool) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if scene_pack_enabled(&transaction)? != enabled {
            transaction.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE \
                 SET value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![ENABLED_KEY, if enabled { "true" } else { "false" }],
            )?;
            let assets: BTreeSet<String> = {
                let mut statement = transaction.prepare(
                    "SELECT asset_id FROM asset_embeddings \
                     WHERE model_identity = ?1 AND preprocess_version = ?2 \
                     UNION SELECT asset_id FROM plugin_results WHERE plugin_id = ?3",
                )?;
                statement
                    .query_map(
                        params![SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION, AURORA.id],
                        |row| row.get(0),
                    )?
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

    /// The stored embedding for `model`, as single-precision floats.
    pub fn embedding(
        &self,
        asset_id: Uuid,
        model: EmbeddingModel<'_>,
    ) -> Result<Option<Vec<f32>>, DbError> {
        let bytes: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT vector FROM asset_embeddings WHERE asset_id = ?1 \
                 AND model_identity = ?2 AND preprocess_version = ?3",
                params![
                    asset_id.to_string(),
                    model.identity,
                    model.preprocess_version
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(bytes.map(|bytes| decode(&bytes)))
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::JobKind;
    use uuid::Uuid;

    use super::{
        EmbeddingModel, NewEmbedding, SceneInstallation, SceneRequest, decode, encode,
        vision_job_from_payload,
    };
    use crate::test_support::{key, register};
    use crate::{Database, DbError, JobOrigin};

    const MODEL: EmbeddingModel<'static> = EmbeddingModel {
        identity: "siglip2-test",
        preprocess_version: 1,
    };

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

    fn jobs(db: &Database) -> Vec<(String, String)> {
        let mut statement = db
            .connection
            .prepare(
                "SELECT payload_json, state FROM jobs WHERE kind = 'vision_embedding' \
                 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn store(db: &mut Database, asset: Uuid, vector: &[f32]) -> Result<(), DbError> {
        db.record_embedding(
            asset,
            &NewEmbedding {
                model: MODEL,
                vector,
                preview_sha256: Some(&"a".repeat(64)),
                duration_ms: 120,
            },
        )
    }

    #[test]
    fn only_previewed_assets_without_an_embedding_are_queued_once() {
        let (mut db, first, second) = library();
        ready_preview(&db, first);
        assert_eq!(
            db.queue_missing_embeddings(MODEL, JobOrigin::Automatic)
                .unwrap(),
            1
        );
        // Idempotent while the job is queued.
        assert_eq!(
            db.queue_missing_embeddings(MODEL, JobOrigin::Automatic)
                .unwrap(),
            0
        );
        let queued = jobs(&db);
        assert_eq!(queued.len(), 1);
        assert_eq!(vision_job_from_payload(&queued[0].0).unwrap(), first);

        ready_preview(&db, second);
        store(&mut db, first, &[0.6, 0.8]).unwrap();
        assert_eq!(
            db.queue_missing_embeddings(MODEL, JobOrigin::Automatic)
                .unwrap(),
            1
        );
        assert_eq!(jobs(&db).len(), 2);
        // A different preprocessing version needs its own embeddings.
        let next = EmbeddingModel {
            preprocess_version: 2,
            ..MODEL
        };
        assert_eq!(
            db.queue_missing_embeddings(next, JobOrigin::User).unwrap(),
            2
        );
    }

    #[test]
    fn a_finished_job_is_queued_again_when_its_embedding_is_missing() {
        let (mut db, first, _) = library();
        ready_preview(&db, first);
        db.queue_missing_embeddings(MODEL, JobOrigin::Automatic)
            .unwrap();
        db.connection
            .execute(
                "UPDATE jobs SET state = 'failed' WHERE kind = 'vision_embedding'",
                [],
            )
            .unwrap();
        assert_eq!(
            db.queue_missing_embeddings(MODEL, JobOrigin::User).unwrap(),
            1
        );
        assert_eq!(jobs(&db)[0].1, "queued");
        assert_eq!(
            JobKind::from_stored("vision_embedding"),
            Some(JobKind::VisionEmbedding)
        );
    }

    #[test]
    fn chosen_images_are_queued_once_and_unpreviewed_ones_wait() {
        let (mut db, first, second) = library();
        ready_preview(&db, first);
        let request = db
            .request_embeddings(&[first, second, first], MODEL, JobOrigin::User)
            .unwrap();
        assert_eq!(
            request,
            SceneRequest {
                queued: 1,
                already: 0
            }
        );
        let again = db
            .request_embeddings(&[first], MODEL, JobOrigin::User)
            .unwrap();
        assert_eq!(
            again,
            SceneRequest {
                queued: 0,
                already: 1
            }
        );
        store(&mut db, first, &[0.6, 0.8]).unwrap();
        let done = db
            .request_embeddings(&[first], MODEL, JobOrigin::User)
            .unwrap();
        assert_eq!(
            done,
            SceneRequest {
                queued: 0,
                already: 1
            }
        );
    }

    fn install(db: &mut Database) {
        db.set_scene_pack_installation(Some(&SceneInstallation {
            model_artifact: "m".to_owned(),
            model_file: "m.onnx".to_owned(),
            runtime_artifact: "r".to_owned(),
            runtime_dir: "r".to_owned(),
            library: "lib".to_owned(),
            runtime_files: Vec::new(),
        }))
        .unwrap();
    }

    fn record_preview(db: &mut Database, asset: Uuid) {
        let image = |path: &str| crate::StoredPreviewImage {
            path: mochi_core::CacheRelativePath::parse(path).unwrap(),
            image: mochi_core::preview::EncodedImage {
                sha256: "a".repeat(64),
                width: 10,
                height: 10,
                byte_length: 10,
            },
        };
        db.record_preview(
            asset,
            mochi_core::preview::PreviewOrigin::Embedded,
            &image("previews/p.webp"),
            &image("previews/t.webp"),
            &mochi_core::preview::RawMetadata::default(),
        )
        .unwrap();
    }

    #[test]
    fn new_previews_are_embedded_only_while_the_pack_is_installed_and_on() {
        let (mut db, first, second) = library();
        record_preview(&mut db, first);
        assert!(jobs(&db).is_empty(), "no pack installed");
        install(&mut db);
        record_preview(&mut db, first);
        assert!(jobs(&db).is_empty(), "installed but off");
        db.set_scene_pack_enabled(true).unwrap();
        record_preview(&mut db, second);
        let queued = jobs(&db);
        assert_eq!(queued.len(), 1);
        assert_eq!(vision_job_from_payload(&queued[0].0).unwrap(), second);
        // A preview made again keeps the one job.
        record_preview(&mut db, second);
        assert_eq!(jobs(&db).len(), 1);
    }

    #[test]
    fn embeddings_round_trip_through_half_precision() {
        let (mut db, first, _) = library();
        assert!(!db.has_embedding(first, MODEL).unwrap());
        let vector: Vec<f32> = (0..768).map(|i| ((i as f32) * 0.37).sin() * 0.05).collect();
        store(&mut db, first, &vector).unwrap();
        assert!(db.has_embedding(first, MODEL).unwrap());
        let stored = db.embedding(first, MODEL).unwrap().unwrap();
        assert_eq!(stored.len(), 768);
        let worst = vector
            .iter()
            .zip(&stored)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(worst < 1e-4, "half precision error {worst}");
        // Storing again replaces the old vector.
        store(&mut db, first, &[1.0, 0.0]).unwrap();
        assert_eq!(db.embedding(first, MODEL).unwrap().unwrap(), vec![1.0, 0.0]);
    }

    #[test]
    fn invalid_vectors_and_unknown_assets_are_rejected() {
        let (mut db, first, _) = library();
        assert!(matches!(
            store(&mut db, first, &[]),
            Err(DbError::InvalidStoredValue(_))
        ));
        assert!(matches!(
            store(&mut db, first, &[f32::NAN]),
            Err(DbError::InvalidStoredValue(_))
        ));
        assert!(matches!(
            store(&mut db, Uuid::new_v4(), &[1.0]),
            Err(DbError::UnknownAsset)
        ));
    }

    /// A prompt's own vector as an image embedding: the image "looks
    /// exactly like" that prompt.
    fn looks_like(prompt: &str) -> Vec<f32> {
        let bytes = include_bytes!("../../mochi-core/src/scene/prompts-v1.f32");
        let row = mochi_core::scene::PROMPTS
            .iter()
            .position(|p| *p == prompt)
            .unwrap();
        let dims = mochi_core::vision::VISION_EMBEDDING_DIMS;
        bytes[row * dims * 4..(row + 1) * dims * 4]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    }

    fn scene(db: &mut Database, asset: Uuid, prompt: &str) {
        db.record_embedding(
            asset,
            &NewEmbedding {
                model: EmbeddingModel {
                    identity: mochi_core::vision::SCENE_MODEL_IDENTITY,
                    preprocess_version: mochi_core::vision::VISION_PREPROCESS_VERSION,
                },
                vector: &looks_like(prompt),
                preview_sha256: None,
                duration_ms: 1,
            },
        )
        .unwrap();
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

    #[test]
    fn scene_tags_need_no_analysis_and_follow_the_switch() {
        let (mut db, first, second) = library();
        scene(&mut db, first, "a photo of fireworks.");
        // Off by default: the embedding is stored but shows nothing.
        assert!(!db.scene_pack_enabled().unwrap());
        assert!(ai_tags(&mut db, first).is_empty());

        db.set_scene_pack_enabled(true).unwrap();
        assert!(ai_tags(&mut db, first).contains(&"fireworks".to_owned()));
        assert_eq!(db.search_assets("fireworks", None, 10).unwrap().len(), 1);
        // Stored while on, a new embedding projects at once.
        scene(&mut db, second, "a photo of a baseball game.");
        assert!(ai_tags(&mut db, second).contains(&"baseball".to_owned()));

        db.set_scene_pack_enabled(false).unwrap();
        assert!(ai_tags(&mut db, first).is_empty());
        assert!(ai_tags(&mut db, second).is_empty());
    }

    #[test]
    fn the_packs_replace_the_description_models_tags_on_images_they_tagged() {
        let (mut db, first, second) = library();
        for asset in [first, second] {
            crate::test_support::analyze(&mut db, asset, &["sky", "fireworks show"], &["nature"]);
        }
        scene(&mut db, first, "a photo of fireworks.");
        // Off: the model's tags show.
        assert!(ai_tags(&mut db, first).contains(&"sky".to_owned()));

        db.set_scene_pack_enabled(true).unwrap();
        let tags = ai_tags(&mut db, first);
        assert!(tags.contains(&"fireworks".to_owned()), "{tags:?}");
        assert!(!tags.contains(&"sky".to_owned()), "{tags:?}");
        assert!(!tags.contains(&"fireworks show".to_owned()), "{tags:?}");
        // Not embedded yet: the model's tags stay until the pack looks at it.
        assert!(ai_tags(&mut db, second).contains(&"sky".to_owned()));
        scene(&mut db, second, "a photo of a baseball game.");
        let tags = ai_tags(&mut db, second);
        assert!(
            tags.contains(&"baseball".to_owned()) && !tags.contains(&"sky".to_owned()),
            "{tags:?}"
        );

        db.set_scene_pack_enabled(false).unwrap();
        assert!(ai_tags(&mut db, first).contains(&"sky".to_owned()));
    }

    #[test]
    fn user_edits_win_over_scene_tags() {
        let (mut db, first, _) = library();
        db.set_scene_pack_enabled(true).unwrap();
        scene(&mut db, first, "a photo of fireworks.");
        db.edit_asset_tags(
            first,
            &crate::TagEdits {
                remove: vec!["fireworks".to_owned()],
                ..crate::TagEdits::default()
            },
        )
        .unwrap();
        assert!(!ai_tags(&mut db, first).contains(&"fireworks".to_owned()));
    }

    #[test]
    fn the_scene_pack_replaces_the_aurora_plugins_tags() {
        let (mut db, first, _) = library();
        crate::test_support::analyze(
            &mut db,
            first,
            &["aurora borealis", "night sky", "stars", "snow", "trees"],
            &["nature"],
        );
        let scores = [("aurora", 0.95), ("green", 0.99), ("red", 0.9)]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect();
        db.record_plugin_result(first, "aurora", "bonsai-27b-q1", &scores, 3200)
            .unwrap();
        assert!(ai_tags(&mut db, first).contains(&"red aurora".to_owned()));

        // On, with an image the scene pack finds no aurora in (a real cat
        // photo's embedding): the plugin's colour tags go and none replace them.
        let reference: serde_json::Value = serde_json::from_str(include_str!(
            "../../mochi-vision-worker/tests/fixtures/reference.json"
        ))
        .unwrap();
        let cat: Vec<f32> = reference["embeddings"]["chelsea"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_f64().unwrap() as f32)
            .collect();
        db.record_embedding(
            first,
            &NewEmbedding {
                model: EmbeddingModel {
                    identity: mochi_core::vision::SCENE_MODEL_IDENTITY,
                    preprocess_version: mochi_core::vision::VISION_PREPROCESS_VERSION,
                },
                vector: &cat,
                preview_sha256: None,
                duration_ms: 1,
            },
        )
        .unwrap();
        db.set_scene_pack_enabled(true).unwrap();
        let tags = ai_tags(&mut db, first);
        assert!(!tags.iter().any(|tag| tag.ends_with(" aurora")), "{tags:?}");
        // The description model's own tags are hidden while the packs tag the image.
        assert!(!tags.contains(&"aurora borealis".to_owned()), "{tags:?}");

        // Off again: the plugin's tags return without a new model run.
        db.set_scene_pack_enabled(false).unwrap();
        let tags = ai_tags(&mut db, first);
        assert!(tags.contains(&"red aurora".to_owned()));
        assert!(tags.contains(&"green aurora".to_owned()));
    }

    #[test]
    fn the_installation_record_round_trips_and_can_be_forgotten() {
        let (mut db, _, _) = library();
        assert_eq!(db.scene_pack_installation().unwrap(), None);
        let installation = super::SceneInstallation {
            model_artifact: "siglip2-base-patch16-256-onnx".to_owned(),
            model_file: "vision_model.onnx".to_owned(),
            runtime_artifact: "onnxruntime-1.31.1-linux-x64".to_owned(),
            runtime_dir: "runtimes/onnxruntime-1.31.1-linux-x64".to_owned(),
            library: "libonnxruntime.so.1.31.1".to_owned(),
            runtime_files: vec![("libonnxruntime.so.1.31.1".to_owned(), "ab".repeat(32))],
        };
        db.set_scene_pack_installation(Some(&installation)).unwrap();
        assert_eq!(db.scene_pack_installation().unwrap(), Some(installation));
        db.set_scene_pack_installation(None).unwrap();
        assert_eq!(db.scene_pack_installation().unwrap(), None);
    }

    #[test]
    fn counts_follow_previews_jobs_and_embeddings() {
        let (mut db, first, second) = library();
        ready_preview(&db, first);
        ready_preview(&db, second);
        let counts = |db: &Database| db.scene_counts(MODEL).unwrap();
        assert_eq!(
            counts(&db),
            super::SceneCounts {
                embedded: 0,
                pending: 0,
                missing: 2
            }
        );
        db.queue_missing_embeddings(MODEL, JobOrigin::User).unwrap();
        assert_eq!(counts(&db).pending, 2);
        store(&mut db, first, &[1.0, 0.0]).unwrap();
        assert_eq!(counts(&db).embedded, 1);
        assert_eq!(counts(&db).missing, 1);
    }

    #[test]
    fn remove_deletes_results_cancels_jobs_and_clears_tags() {
        let (mut db, first, second) = library();
        ready_preview(&db, second);
        db.set_scene_pack_enabled(true).unwrap();
        scene(&mut db, first, "a photo of fireworks.");
        db.queue_missing_embeddings(MODEL, JobOrigin::User).unwrap();
        assert!(ai_tags(&mut db, first).contains(&"fireworks".to_owned()));

        db.remove_scene_pack().unwrap();
        assert!(!db.scene_pack_enabled().unwrap());
        assert_eq!(db.scene_pack_installation().unwrap(), None);
        let scene_model = EmbeddingModel {
            identity: mochi_core::vision::SCENE_MODEL_IDENTITY,
            preprocess_version: mochi_core::vision::VISION_PREPROCESS_VERSION,
        };
        assert!(!db.has_embedding(first, scene_model).unwrap());
        assert!(jobs(&db).iter().all(|(_, state)| state == "cancelled"));
        assert!(ai_tags(&mut db, first).is_empty());
    }

    #[test]
    fn half_precision_encoding_is_little_endian() {
        assert_eq!(encode(&[1.0]), vec![0x00, 0x3c]);
        assert_eq!(decode(&[0x00, 0x3c, 0x00, 0xbc]), vec![1.0, -1.0]);
    }
}
