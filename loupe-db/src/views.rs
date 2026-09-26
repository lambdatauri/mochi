//! Read models for the user interface, served from read-only pooled
//! connections so browsing never waits on the writer.

use loupe_core::JobKind;
use loupe_core::preview::{PREVIEW_GENERATOR_VERSION, RawMetadata};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::previews::{read_preview, read_raw_metadata};
use crate::{DbError, LibraryCounts, PooledReader, PreviewRecord};

/// Work waiting or running for one job kind.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct QueueDepth {
    pub queued: u64,
    pub running: u64,
    pub failed: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dashboard {
    pub counts: LibraryCounts,
    pub sources: u64,
    pub orphaned_images: u64,
    pub previews_ready: u64,
    pub previews_failed: u64,
    pub hashing: QueueDepth,
    pub previews: QueueDepth,
    /// WebP conversions of older JPEG previews (ADR 0011).
    pub conversions: QueueDepth,
    pub scans: QueueDepth,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSummary {
    pub id: Uuid,
    pub display_path: String,
    pub online: bool,
    /// Retained locations in this source.
    pub file_copies: u64,
    pub scan_generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationAvailability {
    Online,
    Offline,
    Missing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocationView {
    pub source_id: Uuid,
    pub source_display_path: String,
    pub relative_display_path: String,
    pub byte_length: u64,
    pub availability: LocationAvailability,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssetDetail {
    pub asset_id: Uuid,
    /// `blake3:<hex>` of the complete original file.
    pub content_hash: String,
    pub byte_length: u64,
    pub discovered_at: String,
    pub locations: Vec<LocationView>,
    pub orphaned: bool,
    pub orphan_display_path: Option<String>,
    pub preview: Option<PreviewRecord>,
    pub metadata: Option<RawMetadata>,
}

impl PooledReader {
    pub fn source_removal_impact(&self, id: Uuid) -> Result<crate::SourceRemovalImpact, DbError> {
        crate::sources::removal_impact(self, id)
    }
    pub fn dashboard(&self) -> Result<Dashboard, DbError> {
        dashboard(self)
    }

    pub fn pending_preview_conversions(&self) -> Result<u64, DbError> {
        crate::previews::pending_conversions(self)
    }

    pub fn sources(&self) -> Result<Vec<SourceSummary>, DbError> {
        sources(self)
    }

    pub fn asset_detail(&self, asset_id: Uuid) -> Result<Option<AssetDetail>, DbError> {
        asset_detail(self, asset_id)
    }

    /// The current preview record, for serving cached files.
    pub fn preview(&self, asset_id: Uuid) -> Result<Option<PreviewRecord>, DbError> {
        read_preview(self, asset_id)
    }
}

fn count(value: i64, what: &'static str) -> Result<u64, DbError> {
    u64::try_from(value).map_err(|_| DbError::InvalidStoredValue(what))
}

pub(crate) fn library_counts(connection: &Connection) -> Result<LibraryCounts, DbError> {
    let (unique_images, file_copies, offline_images): (i64, i64, i64) = connection.query_row(
        "SELECT \
         (SELECT COUNT(DISTINCT asset_id) FROM file_locations \
          WHERE availability != 'missing'), \
         (SELECT COUNT(*) FROM file_locations WHERE availability != 'missing'), \
         (SELECT COUNT(*) FROM (SELECT asset_id FROM file_locations \
          WHERE availability != 'missing' GROUP BY asset_id \
          HAVING SUM(availability = 'online') = 0))",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let unique_images = count(unique_images, "file_locations")?;
    let file_copies = count(file_copies, "file_locations")?;
    Ok(LibraryCounts {
        unique_images,
        file_copies,
        duplicate_copies: file_copies.saturating_sub(unique_images),
        offline_images: count(offline_images, "file_locations")?,
    })
}

fn queue(connection: &Connection, kind: JobKind) -> Result<QueueDepth, DbError> {
    let (queued, running, failed): (i64, i64, i64) = connection.query_row(
        "SELECT COALESCE(SUM(state = 'queued'), 0), COALESCE(SUM(state = 'running'), 0), \
         COALESCE(SUM(state = 'failed'), 0) FROM jobs WHERE kind = ?1",
        [kind.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(QueueDepth {
        queued: count(queued, "jobs")?,
        running: count(running, "jobs")?,
        failed: count(failed, "jobs")?,
    })
}

pub(crate) fn dashboard(connection: &Connection) -> Result<Dashboard, DbError> {
    let (sources, orphaned, ready, failed): (i64, i64, i64, i64) = connection.query_row(
        "SELECT (SELECT COUNT(*) FROM library_sources), \
         (SELECT COUNT(*) FROM content_assets WHERE orphaned_at IS NOT NULL), \
         (SELECT COUNT(*) FROM previews p WHERE p.generator_version = ?1 \
          AND p.status = 'ready' AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = p.asset_id AND l.availability != 'missing')), \
         (SELECT COUNT(*) FROM previews p WHERE p.generator_version = ?1 \
          AND p.status = 'failed' AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = p.asset_id AND l.availability != 'missing'))",
        [PREVIEW_GENERATOR_VERSION],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    Ok(Dashboard {
        counts: library_counts(connection)?,
        sources: count(sources, "library_sources")?,
        orphaned_images: count(orphaned, "content_assets")?,
        previews_ready: count(ready, "previews")?,
        previews_failed: count(failed, "previews")?,
        hashing: queue(connection, JobKind::FullFileHashing)?,
        previews: queue(connection, JobKind::PreviewGeneration)?,
        conversions: queue(connection, JobKind::PreviewConversion)?,
        scans: queue(connection, JobKind::SourceReconciliation)?,
    })
}

fn sources(connection: &Connection) -> Result<Vec<SourceSummary>, DbError> {
    let mut statement = connection.prepare(
        "SELECT s.id, s.display_path, s.availability, s.scan_generation, \
         (SELECT COUNT(*) FROM file_locations l \
          WHERE l.source_id = s.id AND l.availability != 'missing') \
         FROM library_sources s ORDER BY s.created_at, s.rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (id, display_path, availability, generation, copies) = row?;
        Ok(SourceSummary {
            id: Uuid::parse_str(&id)?,
            display_path,
            online: availability == "online",
            file_copies: count(copies, "file_locations")?,
            scan_generation: count(generation, "library_sources.scan_generation")?,
        })
    })
    .collect()
}

fn asset_detail(connection: &Connection, asset_id: Uuid) -> Result<Option<AssetDetail>, DbError> {
    let asset = asset_id.to_string();
    type AssetHeader = (Vec<u8>, i64, String, bool, Option<String>);
    let header: Option<AssetHeader> = connection
        .query_row(
            "SELECT content_hash, byte_length, discovered_at, orphaned_at IS NOT NULL, orphan_display_path FROM content_assets WHERE id = ?1",
            [&asset],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((digest, byte_length, discovered_at, orphaned, orphan_display_path)) = header else {
        return Ok(None);
    };
    let digest: [u8; 32] = digest
        .try_into()
        .map_err(|_| DbError::InvalidStoredValue("content_assets.content_hash"))?;
    let byte_length = count(byte_length, "content_assets.byte_length")?;
    let mut statement = connection.prepare(
        "SELECT l.source_id, s.display_path, l.relative_display_path, l.byte_length, \
         l.availability FROM file_locations l JOIN library_sources s ON s.id = l.source_id \
         WHERE l.asset_id = ?1 ORDER BY l.availability = 'missing', s.display_path, \
         l.relative_display_path",
    )?;
    let locations = statement
        .query_map(params![asset], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .map(|row| {
            let (source, source_path, relative, length, availability) = row?;
            Ok(LocationView {
                source_id: Uuid::parse_str(&source)?,
                source_display_path: source_path,
                relative_display_path: relative,
                byte_length: count(length, "file_locations.byte_length")?,
                availability: match availability.as_str() {
                    "online" => LocationAvailability::Online,
                    "offline" => LocationAvailability::Offline,
                    "missing" => LocationAvailability::Missing,
                    _ => return Err(DbError::InvalidStoredValue("file_locations.availability")),
                },
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;
    Ok(Some(AssetDetail {
        asset_id,
        content_hash: loupe_core::ContentHash::blake3(digest, byte_length).to_string(),
        byte_length,
        discovered_at,
        locations,
        orphaned,
        orphan_display_path,
        preview: read_preview(connection, asset_id)?,
        metadata: read_raw_metadata(connection, asset_id)?,
    }))
}

#[cfg(test)]
mod tests {
    use loupe_core::CacheRelativePath;
    use loupe_core::preview::{EncodedImage, PreviewOrigin, RawMetadata};

    use crate::test_support::{key, register};
    use crate::{
        Database, LocationAvailability, PreviewRecord, PreviewState, ReadPool, ReadPoolOptions,
        StoredPreviewImage,
    };

    #[test]
    fn views_summarize_the_library_for_the_interface() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "2026/a.cr3", 1, 0);
        register(&mut db, source, "copy/a.cr3", 1, 0);
        let other = register(&mut db, source, "b.nef", 2, 0);
        let image = |path: &str| StoredPreviewImage {
            path: CacheRelativePath::parse(path).unwrap(),
            image: EncodedImage {
                width: 3,
                height: 2,
                byte_length: 1,
                sha256: "00".repeat(32),
            },
        };
        db.record_preview(
            asset,
            PreviewOrigin::Embedded,
            &image("previews/v/aa/a.jpg"),
            &image("previews/v/aa/a.thumb.jpg"),
            &RawMetadata {
                model: Some("EOS".to_owned()),
                ..RawMetadata::default()
            },
        )
        .unwrap();

        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let reader = pool.get().unwrap();
        let dashboard = reader.dashboard().unwrap();
        assert_eq!(dashboard.counts.unique_images, 2);
        assert_eq!(dashboard.counts.duplicate_copies, 1);
        assert_eq!(dashboard.sources, 1);
        assert_eq!(dashboard.previews_ready, 1);
        // One preview job per asset; the recorded one is still queued here.
        assert_eq!(dashboard.previews.queued, 2);
        assert_eq!(dashboard.hashing.queued, 0);

        let sources = reader.sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].file_copies, 3);

        let page = reader.browse_assets(None, 10).unwrap();
        let tile = page
            .assets
            .iter()
            .find(|tile| tile.asset_id == asset)
            .unwrap();
        assert_eq!(tile.display_path, "2026/a.cr3");
        assert_eq!(tile.preview, PreviewState::Ready);
        let pending = page
            .assets
            .iter()
            .find(|tile| tile.asset_id == other)
            .unwrap();
        assert_eq!(pending.preview, PreviewState::Pending);

        let detail = reader.asset_detail(asset).unwrap().unwrap();
        assert_eq!(detail.locations.len(), 2);
        assert!(detail.content_hash.starts_with("blake3:0101"));
        assert!(
            detail
                .locations
                .iter()
                .all(|location| location.availability == LocationAvailability::Online)
        );
        assert!(matches!(detail.preview, Some(PreviewRecord::Ready { .. })));
        assert_eq!(detail.metadata.unwrap().model.as_deref(), Some("EOS"));
        assert!(reader.asset_detail(uuid::Uuid::new_v4()).unwrap().is_none());
    }
}
