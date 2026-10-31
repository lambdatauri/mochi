//! Scene-pack image embeddings (plan §6.7, ADR 0029): the `vision_embedding`
//! job queue and the `asset_embeddings` store. Tags are derived from stored
//! embeddings when the projection is built.

use half::f16;
use mochi_core::JobKind;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Database, DbError, JobOrigin};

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

fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(2)
        .map(|pair| f16::from_le_bytes([pair[0], pair[1]]).to_f32())
        .collect()
}

impl Database {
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

    pub fn has_embedding(
        &self,
        asset_id: Uuid,
        model: EmbeddingModel<'_>,
    ) -> Result<bool, DbError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM asset_embeddings WHERE asset_id = ?1 \
             AND model_identity = ?2 AND preprocess_version = ?3)",
            params![
                asset_id.to_string(),
                model.identity,
                model.preprocess_version
            ],
            |row| row.get(0),
        )?)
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

    use super::{EmbeddingModel, NewEmbedding, decode, encode, vision_job_from_payload};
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

    #[test]
    fn half_precision_encoding_is_little_endian() {
        assert_eq!(encode(&[1.0]), vec![0x00, 0x3c]);
        assert_eq!(decode(&[0x00, 0x3c, 0x00, 0xbc]), vec![1.0, -1.0]);
    }
}
