//! Preview records, RAW metadata, and preview generation and WebP conversion
//! scheduling.

use mochi_core::preview::{
    EncodedImage, PREVIEW_GENERATOR_VERSION, PreviewErrorKind, PreviewFailure, PreviewOrigin,
    RawMetadata,
};
use mochi_core::{CacheRelativePath, ContentHash, JobKind, PathKey};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use crate::{Database, DbError};

/// A physical copy the preview worker may read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewCandidate {
    pub source_id: Uuid,
    pub source_root: PathKey,
    pub relative_path: PathKey,
}

/// A cached file and what the worker reported about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredPreviewImage {
    pub path: CacheRelativePath,
    pub image: EncodedImage,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreviewRecord {
    Ready {
        origin: PreviewOrigin,
        preview: StoredPreviewImage,
        thumbnail: StoredPreviewImage,
    },
    Failed(PreviewFailure),
}

/// Queue preview generation for `asset_id` unless a preview row (ready or
/// permanently failed) exists for the current generator. A finished job with
/// the same key is requeued, so an asset whose copies were all offline gets
/// another chance when a copy is registered again.
pub(crate) fn enqueue_if_missing(
    transaction: &Transaction<'_>,
    asset_id: &str,
) -> Result<(), DbError> {
    let key = format!(
        "{}:{asset_id}:{PREVIEW_GENERATOR_VERSION}",
        JobKind::PreviewGeneration.as_str()
    );
    let payload = serde_json::json!({ "asset_id": asset_id }).to_string();
    transaction.execute(
        "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
         SELECT ?1, ?2, ?3, ?4, 0 \
         WHERE NOT EXISTS (SELECT 1 FROM previews \
                           WHERE asset_id = ?5 AND generator_version = ?6) \
         ON CONFLICT(idempotency_key) DO UPDATE SET \
         state = 'queued', attempts = 0, available_at = 0, \
         lease_expires_at = NULL, lease_token = NULL, \
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE jobs.state IN ('completed', 'failed', 'cancelled')",
        params![
            Uuid::new_v4().to_string(),
            JobKind::PreviewGeneration.as_str(),
            key,
            payload,
            asset_id,
            PREVIEW_GENERATOR_VERSION
        ],
    )?;
    Ok(())
}

/// Ready current-generator previews still stored as JPEG (ADR 0011).
const JPEG_PREVIEWS: &str = "FROM previews WHERE generator_version = ?1 AND status = 'ready' \
     AND (preview_path LIKE '%.jpg' OR thumbnail_path LIKE '%.jpg')";

fn conversion_key(asset_id: &str, preview_sha256: &str) -> String {
    format!(
        "{}:{asset_id}:{preview_sha256}",
        JobKind::PreviewConversion.as_str()
    )
}

/// How many previews still wait for their WebP conversion.
pub(crate) fn pending_conversions(connection: &Connection) -> Result<u64, DbError> {
    let count: i64 = connection.query_row(
        &format!("SELECT COUNT(*) {JPEG_PREVIEWS}"),
        [PREVIEW_GENERATOR_VERSION],
        |row| row.get(0),
    )?;
    u64::try_from(count).map_err(|_| DbError::InvalidStoredValue("previews"))
}

impl Database {
    /// Queue a WebP conversion for up to `limit` JPEG previews that have
    /// never had one, and return how many were queued. Keyed by the JPEG's
    /// hash, so a failed conversion is not retried at every start, while a
    /// regenerated JPEG gets its own. Call until it returns 0.
    pub fn enqueue_preview_conversions(&mut self, limit: u32, now: i64) -> Result<u64, DbError> {
        let candidates: Vec<(String, String)> = {
            let mut statement = self.connection.prepare(&format!(
                "SELECT asset_id, preview_sha256 {JPEG_PREVIEWS} \
                 AND NOT EXISTS (SELECT 1 FROM jobs WHERE idempotency_key = \
                 ?2 || ':' || asset_id || ':' || preview_sha256) \
                 ORDER BY generated_at, asset_id LIMIT ?3"
            ))?;
            statement
                .query_map(
                    params![
                        PREVIEW_GENERATOR_VERSION,
                        JobKind::PreviewConversion.as_str(),
                        limit
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .collect::<Result<_, _>>()?
        };
        let transaction = self.connection.transaction()?;
        for (asset, sha256) in &candidates {
            transaction.execute(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(idempotency_key) DO NOTHING",
                params![
                    Uuid::new_v4().to_string(),
                    JobKind::PreviewConversion.as_str(),
                    conversion_key(asset, sha256),
                    serde_json::json!({ "asset_id": asset }).to_string(),
                    now
                ],
            )?;
        }
        transaction.commit()?;
        Ok(candidates.len() as u64)
    }

    pub fn pending_preview_conversions(&self) -> Result<u64, DbError> {
        pending_conversions(&self.connection)
    }

    /// Swap a JPEG preview for its WebP conversion, only if the row still
    /// names `jpeg_preview`; a regeneration in the meantime wins. Returns
    /// whether the row changed.
    pub fn replace_preview_images(
        &mut self,
        asset_id: Uuid,
        jpeg_preview: &CacheRelativePath,
        preview: &StoredPreviewImage,
        thumbnail: &StoredPreviewImage,
    ) -> Result<bool, DbError> {
        let changed = self.connection.execute(
            "UPDATE previews SET preview_path = ?3, preview_sha256 = ?4, preview_width = ?5, \
             preview_height = ?6, preview_bytes = ?7, thumbnail_path = ?8, \
             thumbnail_sha256 = ?9, thumbnail_width = ?10, thumbnail_height = ?11, \
             thumbnail_bytes = ?12 \
             WHERE asset_id = ?1 AND generator_version = ?2 AND status = 'ready' \
             AND preview_path = ?13",
            params![
                asset_id.to_string(),
                PREVIEW_GENERATOR_VERSION,
                preview.path.as_str(),
                preview.image.sha256,
                preview.image.width,
                preview.image.height,
                sql_bytes(preview.image.byte_length)?,
                thumbnail.path.as_str(),
                thumbnail.image.sha256,
                thumbnail.image.width,
                thumbnail.image.height,
                sql_bytes(thumbnail.image.byte_length)?,
                jpeg_preview.as_str()
            ],
        )?;
        Ok(changed == 1)
    }

    /// The asset's content hash and its online copies in online sources, in
    /// the order they should be tried. `None` when the asset does not exist.
    pub fn preview_candidates(
        &self,
        asset_id: Uuid,
    ) -> Result<Option<(ContentHash, Vec<PreviewCandidate>)>, DbError> {
        let asset = asset_id.to_string();
        let hash: Option<(Vec<u8>, i64)> = self
            .connection
            .query_row(
                "SELECT content_hash, byte_length FROM content_assets WHERE id = ?1",
                [&asset],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((digest, byte_length)) = hash else {
            return Ok(None);
        };
        let digest: [u8; 32] = digest
            .try_into()
            .map_err(|_| DbError::InvalidStoredValue("content_assets.content_hash"))?;
        let byte_length = u64::try_from(byte_length)
            .map_err(|_| DbError::InvalidStoredValue("content_assets.byte_length"))?;
        let mut statement = self.connection.prepare(
            "SELECT s.id, s.path_key, l.relative_path_key FROM file_locations l \
             JOIN library_sources s ON s.id = l.source_id \
             WHERE l.asset_id = ?1 AND l.availability = 'online' AND s.availability = 'online' \
             ORDER BY l.rowid",
        )?;
        let candidates = statement
            .query_map([&asset], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .map(|row| {
                let (source, root, relative) = row?;
                Ok(PreviewCandidate {
                    source_id: Uuid::parse_str(&source)?,
                    source_root: PathKey::from_bytes(root),
                    relative_path: PathKey::from_bytes(relative),
                })
            })
            .collect::<Result<Vec<_>, DbError>>()?;
        Ok(Some((ContentHash::blake3(digest, byte_length), candidates)))
    }

    /// Record a generated preview and the RAW metadata read with it.
    pub fn record_preview(
        &mut self,
        asset_id: Uuid,
        origin: PreviewOrigin,
        preview: &StoredPreviewImage,
        thumbnail: &StoredPreviewImage,
        metadata: &RawMetadata,
    ) -> Result<(), DbError> {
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
            "INSERT INTO previews(asset_id, generator_version, status, origin, \
             preview_path, preview_sha256, preview_width, preview_height, preview_bytes, \
             thumbnail_path, thumbnail_sha256, thumbnail_width, thumbnail_height, \
             thumbnail_bytes) \
             VALUES (?1, ?2, 'ready', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
             ON CONFLICT(asset_id, generator_version) DO UPDATE SET \
             status = 'ready', origin = excluded.origin, \
             preview_path = excluded.preview_path, preview_sha256 = excluded.preview_sha256, \
             preview_width = excluded.preview_width, preview_height = excluded.preview_height, \
             preview_bytes = excluded.preview_bytes, \
             thumbnail_path = excluded.thumbnail_path, \
             thumbnail_sha256 = excluded.thumbnail_sha256, \
             thumbnail_width = excluded.thumbnail_width, \
             thumbnail_height = excluded.thumbnail_height, \
             thumbnail_bytes = excluded.thumbnail_bytes, \
             error_kind = NULL, error_message = NULL, \
             generated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                asset,
                PREVIEW_GENERATOR_VERSION,
                origin_name(origin),
                preview.path.as_str(),
                preview.image.sha256,
                preview.image.width,
                preview.image.height,
                sql_bytes(preview.image.byte_length)?,
                thumbnail.path.as_str(),
                thumbnail.image.sha256,
                thumbnail.image.width,
                thumbnail.image.height,
                sql_bytes(thumbnail.image.byte_length)?
            ],
        )?;
        transaction.execute(
            "INSERT INTO asset_raw_metadata(asset_id, camera_make, camera_model, lens, \
             captured_at, iso, shutter_seconds, aperture, focal_length_mm, raw_width, \
             raw_height) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(asset_id) DO UPDATE SET \
             camera_make = excluded.camera_make, camera_model = excluded.camera_model, \
             lens = excluded.lens, captured_at = excluded.captured_at, iso = excluded.iso, \
             shutter_seconds = excluded.shutter_seconds, aperture = excluded.aperture, \
             focal_length_mm = excluded.focal_length_mm, raw_width = excluded.raw_width, \
             raw_height = excluded.raw_height, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                asset,
                metadata.make,
                metadata.model,
                metadata.lens,
                metadata.captured_at,
                metadata.iso,
                metadata.shutter_seconds,
                metadata.aperture,
                metadata.focal_length_mm,
                metadata.raw_width,
                metadata.raw_height
            ],
        )?;
        if let Some(captured_at) = metadata.captured_at {
            // The Processed section orders by capture time once it is known.
            transaction.execute(
                "UPDATE content_assets SET taken_at = ?2 WHERE id = ?1",
                params![asset, captured_at],
            )?;
        }
        crate::vision::queue_for_new_preview(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }

    /// Record that no copy could produce a preview. A ready preview is never
    /// replaced by a failure.
    pub fn record_preview_failure(
        &mut self,
        asset_id: Uuid,
        failure: &PreviewFailure,
    ) -> Result<(), DbError> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM content_assets WHERE id = ?1)",
            [asset_id.to_string()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(DbError::UnknownAsset);
        }
        self.connection.execute(
            "INSERT INTO previews(asset_id, generator_version, status, error_kind, error_message) \
             VALUES (?1, ?2, 'failed', ?3, ?4) \
             ON CONFLICT(asset_id, generator_version) DO UPDATE SET \
             error_kind = excluded.error_kind, error_message = excluded.error_message, \
             generated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE previews.status = 'failed'",
            params![
                asset_id.to_string(),
                PREVIEW_GENERATOR_VERSION,
                error_kind_name(failure.kind),
                failure.message
            ],
        )?;
        Ok(())
    }

    /// The current generator's preview record for `asset_id`.
    pub fn preview(&self, asset_id: Uuid) -> Result<Option<PreviewRecord>, DbError> {
        read_preview(&self.connection, asset_id)
    }

    pub fn raw_metadata(&self, asset_id: Uuid) -> Result<Option<RawMetadata>, DbError> {
        read_raw_metadata(&self.connection, asset_id)
    }
}

pub(crate) fn read_preview(
    connection: &Connection,
    asset_id: Uuid,
) -> Result<Option<PreviewRecord>, DbError> {
    {
        type Row = (
            String,
            Option<String>,
            [Option<String>; 4],
            [Option<i64>; 6],
            Option<String>,
            Option<String>,
        );
        let row: Option<Row> = connection
            .query_row(
                "SELECT status, origin, preview_path, preview_sha256, thumbnail_path, \
                 thumbnail_sha256, preview_width, preview_height, preview_bytes, \
                 thumbnail_width, thumbnail_height, thumbnail_bytes, error_kind, error_message \
                 FROM previews WHERE asset_id = ?1 AND generator_version = ?2",
                params![asset_id.to_string(), PREVIEW_GENERATOR_VERSION],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        [row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?],
                        [
                            row.get(6)?,
                            row.get(7)?,
                            row.get(8)?,
                            row.get(9)?,
                            row.get(10)?,
                            row.get(11)?,
                        ],
                        row.get(12)?,
                        row.get(13)?,
                    ))
                },
            )
            .optional()?;
        let Some((status, origin, texts, numbers, error_kind, error_message)) = row else {
            return Ok(None);
        };
        let invalid = || DbError::InvalidStoredValue("previews");
        if status == "failed" {
            return Ok(Some(PreviewRecord::Failed(PreviewFailure {
                kind: error_kind
                    .as_deref()
                    .and_then(error_kind_from_name)
                    .ok_or_else(invalid)?,
                message: error_message.unwrap_or_default(),
            })));
        }
        let [
            Some(preview_path),
            Some(preview_sha),
            Some(thumb_path),
            Some(thumb_sha),
        ] = texts
        else {
            return Err(invalid());
        };
        let [
            Some(preview_width),
            Some(preview_height),
            Some(preview_bytes),
            Some(thumb_width),
            Some(thumb_height),
            Some(thumb_bytes),
        ] = numbers
        else {
            return Err(invalid());
        };
        let image = |path: String, sha256: String, width: i64, height: i64, bytes: i64| {
            Ok::<_, DbError>(StoredPreviewImage {
                path: CacheRelativePath::parse(&path).map_err(|_| invalid())?,
                image: EncodedImage {
                    width: u32::try_from(width).map_err(|_| invalid())?,
                    height: u32::try_from(height).map_err(|_| invalid())?,
                    byte_length: u64::try_from(bytes).map_err(|_| invalid())?,
                    sha256,
                },
            })
        };
        Ok(Some(PreviewRecord::Ready {
            origin: origin
                .as_deref()
                .and_then(origin_from_name)
                .ok_or_else(invalid)?,
            preview: image(
                preview_path,
                preview_sha,
                preview_width,
                preview_height,
                preview_bytes,
            )?,
            thumbnail: image(
                thumb_path,
                thumb_sha,
                thumb_width,
                thumb_height,
                thumb_bytes,
            )?,
        }))
    }
}

pub(crate) fn read_raw_metadata(
    connection: &Connection,
    asset_id: Uuid,
) -> Result<Option<RawMetadata>, DbError> {
    {
        connection
            .query_row(
                "SELECT camera_make, camera_model, lens, captured_at, iso, shutter_seconds, \
                 aperture, focal_length_mm, raw_width, raw_height \
                 FROM asset_raw_metadata WHERE asset_id = ?1",
                [asset_id.to_string()],
                |row| {
                    Ok(RawMetadata {
                        make: row.get(0)?,
                        model: row.get(1)?,
                        lens: row.get(2)?,
                        captured_at: row.get(3)?,
                        iso: row.get(4)?,
                        shutter_seconds: row.get(5)?,
                        aperture: row.get(6)?,
                        focal_length_mm: row.get(7)?,
                        raw_width: row.get(8)?,
                        raw_height: row.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(DbError::from)
    }
}

/// Decode the payload of a claimed `preview_generation` job.
pub fn preview_asset_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        asset_id: String,
    }

    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.asset_id)?)
}

fn sql_bytes(value: u64) -> Result<i64, DbError> {
    i64::try_from(value).map_err(|_| DbError::FileTooLarge)
}

const fn origin_name(origin: PreviewOrigin) -> &'static str {
    match origin {
        PreviewOrigin::Embedded => "embedded",
        PreviewOrigin::HalfSizeDemosaic => "half_size_demosaic",
        PreviewOrigin::Decoded => "decoded",
    }
}

fn origin_from_name(name: &str) -> Option<PreviewOrigin> {
    match name {
        "embedded" => Some(PreviewOrigin::Embedded),
        "half_size_demosaic" => Some(PreviewOrigin::HalfSizeDemosaic),
        "decoded" => Some(PreviewOrigin::Decoded),
        _ => None,
    }
}

const ERROR_KINDS: [(PreviewErrorKind, &str); 6] = [
    (PreviewErrorKind::Unsupported, "unsupported"),
    (PreviewErrorKind::Corrupt, "corrupt"),
    (PreviewErrorKind::Io, "io"),
    (PreviewErrorKind::TooLarge, "too_large"),
    (PreviewErrorKind::InvalidRequest, "invalid_request"),
    (PreviewErrorKind::Internal, "internal"),
];

fn error_kind_name(kind: PreviewErrorKind) -> &'static str {
    ERROR_KINDS
        .iter()
        .find(|(candidate, _)| *candidate == kind)
        .map_or("internal", |(_, name)| name)
}

fn error_kind_from_name(name: &str) -> Option<PreviewErrorKind> {
    ERROR_KINDS
        .iter()
        .find(|(_, candidate)| *candidate == name)
        .map(|(kind, _)| *kind)
}

#[cfg(test)]
mod tests {
    use mochi_core::preview::{
        EncodedImage, PreviewErrorKind, PreviewFailure, PreviewOrigin, RawMetadata,
    };
    use mochi_core::{CacheRelativePath, JobKind, JobState};

    use super::{PreviewRecord, StoredPreviewImage, preview_asset_from_payload};
    use crate::Database;
    use crate::DbError;
    use crate::test_support::{key, register};

    fn stored(path: &str) -> StoredPreviewImage {
        StoredPreviewImage {
            path: CacheRelativePath::parse(path).unwrap(),
            image: EncodedImage {
                width: 1536,
                height: 1024,
                byte_length: 42,
                sha256: "ab".repeat(32),
            },
        }
    }

    fn preview_job(db: &mut Database) -> Option<(uuid::Uuid, mochi_core::JobClaim)> {
        let claim = db
            .claim_job_of_kind(JobKind::PreviewGeneration, 0, 60)
            .unwrap()?;
        Some((
            preview_asset_from_payload(&claim.payload_json).unwrap(),
            claim,
        ))
    }

    #[test]
    fn hashing_queues_one_preview_job_per_asset_until_a_record_exists() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 7, 0);
        // A byte-identical copy shares the asset and its job.
        assert_eq!(register(&mut db, source, "copy.cr3", 7, 0), asset);
        let (queued, claim) = preview_job(&mut db).unwrap();
        assert_eq!(queued, asset);
        assert!(preview_job(&mut db).is_none(), "one job per asset");

        let (hash, candidates) = db.preview_candidates(asset).unwrap().unwrap();
        assert_eq!(hash.digest, [7; 32]);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].source_root, key("/photos"));

        // Completing without a record (every copy offline) allows a requeue.
        assert!(db.complete_job(&claim, 0).unwrap());
        register(&mut db, source, "a.cr3", 7, 0);
        let (_, claim) = preview_job(&mut db).unwrap();
        assert_eq!(db.job_state(claim.id).unwrap(), Some(JobState::Running));

        db.record_preview(
            asset,
            PreviewOrigin::Embedded,
            &stored("previews/v1/ab/a.jpg"),
            &stored("previews/v1/ab/a.thumb.jpg"),
            &RawMetadata {
                make: Some("Canon".to_owned()),
                raw_width: 6000,
                raw_height: 4000,
                ..RawMetadata::default()
            },
        )
        .unwrap();
        assert!(db.complete_job(&claim, 0).unwrap());
        register(&mut db, source, "a.cr3", 7, 0);
        assert!(
            preview_job(&mut db).is_none(),
            "a ready preview is not regenerated"
        );
        assert!(matches!(
            db.preview(asset).unwrap(),
            Some(PreviewRecord::Ready {
                origin: PreviewOrigin::Embedded,
                ..
            })
        ));
        assert_eq!(
            db.raw_metadata(asset).unwrap().unwrap().make.as_deref(),
            Some("Canon")
        );

        // A failure never replaces a ready preview.
        let failure = PreviewFailure {
            kind: PreviewErrorKind::Corrupt,
            message: "bad".to_owned(),
        };
        db.record_preview_failure(asset, &failure).unwrap();
        assert!(matches!(
            db.preview(asset).unwrap(),
            Some(PreviewRecord::Ready { .. })
        ));
    }

    #[test]
    fn previews_missing_from_the_cache_are_forgotten_and_regenerated() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let kept = register(&mut db, source, "a.cr3", 1, 0);
        let lost = register(&mut db, source, "b.cr3", 2, 0);
        for (asset, name) in [(kept, "a"), (lost, "b")] {
            db.record_preview(
                asset,
                PreviewOrigin::Embedded,
                &stored(&format!("previews/v1/ab/{name}.webp")),
                &stored(&format!("previews/v1/ab/{name}.thumb.webp")),
                &RawMetadata::default(),
            )
            .unwrap();
        }
        while let Some((_, claim)) = preview_job(&mut db) {
            db.complete_job(&claim, 0).unwrap();
        }

        let forgotten = db
            .forget_missing_previews(&|path| path.starts_with("previews/v1/ab/a"))
            .unwrap();
        assert_eq!(forgotten, 1);
        assert!(matches!(
            db.preview(kept).unwrap(),
            Some(PreviewRecord::Ready { .. })
        ));
        assert!(db.preview(lost).unwrap().is_none());
        // Registering the file again, as a rescan does, queues only the lost one.
        register(&mut db, source, "a.cr3", 1, 0);
        register(&mut db, source, "b.cr3", 2, 0);
        let (asset, _) = preview_job(&mut db).unwrap();
        assert_eq!(asset, lost);
        assert!(preview_job(&mut db).is_none());
    }

    #[test]
    fn permanent_failures_are_recorded_and_not_requeued() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 3, 0);
        let (_, claim) = preview_job(&mut db).unwrap();
        let failure = PreviewFailure {
            kind: PreviewErrorKind::Unsupported,
            message: "not a readable RAW file".to_owned(),
        };
        db.record_preview_failure(asset, &failure).unwrap();
        assert!(db.complete_job(&claim, 0).unwrap());
        register(&mut db, source, "a.cr3", 3, 0);
        assert!(preview_job(&mut db).is_none());
        assert_eq!(
            db.preview(asset).unwrap(),
            Some(PreviewRecord::Failed(failure))
        );
        assert!(
            db.preview_candidates(uuid::Uuid::new_v4())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn removed_asset_cannot_record_a_late_preview() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 3, 0);
        db.remove_source(source, crate::SourceRemovalMode::DeleteIndex)
            .unwrap();
        assert!(matches!(
            db.record_preview(
                asset,
                PreviewOrigin::Embedded,
                &stored("previews/a.jpg"),
                &stored("previews/a.thumb.jpg"),
                &RawMetadata::default()
            ),
            Err(crate::DbError::UnknownAsset)
        ));
        assert!(matches!(
            db.record_preview_failure(
                asset,
                &PreviewFailure {
                    kind: PreviewErrorKind::Unsupported,
                    message: "gone".into()
                }
            ),
            Err(crate::DbError::UnknownAsset)
        ));
    }

    fn ready_jpeg(db: &mut Database, asset: uuid::Uuid) {
        db.record_preview(
            asset,
            PreviewOrigin::Embedded,
            &stored("previews/v/ab/a.jpg"),
            &stored("previews/v/ab/a.thumb.jpg"),
            &RawMetadata::default(),
        )
        .unwrap();
    }

    fn conversion_jobs(db: &Database) -> i64 {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = 'preview_conversion'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn jpeg_previews_get_one_conversion_job_each() -> Result<(), DbError> {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos")?;
        let jpeg = register(&mut db, source, "a.cr3", 1, 0);
        let webp = register(&mut db, source, "b.cr3", 2, 0);
        ready_jpeg(&mut db, jpeg);
        db.record_preview(
            webp,
            PreviewOrigin::Embedded,
            &stored("previews/v/ab/b.webp"),
            &stored("previews/v/ab/b.thumb.webp"),
            &RawMetadata::default(),
        )?;
        assert_eq!(db.pending_preview_conversions()?, 1);
        assert_eq!(db.enqueue_preview_conversions(500, 0)?, 1);
        assert_eq!(
            db.enqueue_preview_conversions(500, 0)?,
            0,
            "never queued twice"
        );
        assert_eq!(conversion_jobs(&db), 1);
        Ok(())
    }

    #[test]
    fn conversion_replaces_only_the_jpeg_it_read() -> Result<(), DbError> {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos")?;
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        ready_jpeg(&mut db, asset);
        let jpeg = CacheRelativePath::parse("previews/v/ab/a.jpg").unwrap();
        let other = CacheRelativePath::parse("previews/v/ab/other.jpg").unwrap();
        let (preview, thumbnail) = (
            stored("previews/v/ab/a.webp"),
            stored("previews/v/ab/a.thumb.webp"),
        );
        assert!(!db.replace_preview_images(asset, &other, &preview, &thumbnail)?);
        assert!(db.replace_preview_images(asset, &jpeg, &preview, &thumbnail)?);
        let Some(PreviewRecord::Ready {
            preview: stored_preview,
            thumbnail: stored_thumbnail,
            ..
        }) = db.preview(asset)?
        else {
            panic!("preview missing");
        };
        assert_eq!(stored_preview.path.as_str(), "previews/v/ab/a.webp");
        assert_eq!(stored_thumbnail.path.as_str(), "previews/v/ab/a.thumb.webp");
        assert_eq!(db.pending_preview_conversions()?, 0);
        assert_eq!(db.enqueue_preview_conversions(500, 0)?, 0);
        Ok(())
    }
}
