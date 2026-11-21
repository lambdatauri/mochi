//! Read models for the user interface, served from read-only pooled
//! connections so browsing never waits on the writer.

use mochi_core::JobKind;
use mochi_core::annotations::{Projection, project};
use mochi_core::preview::{PREVIEW_GENERATOR_VERSION, RawMetadata};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::annotations::{load_layers, load_vocabulary};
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
    /// Sources whose folder cannot be reached, such as on an unplugged disk.
    pub offline_sources: u64,
    pub orphaned_images: u64,
    pub previews_ready: u64,
    pub previews_failed: u64,
    pub hashing: QueueDepth,
    pub previews: QueueDepth,
    /// WebP conversions of older JPEG previews (ADR 0011).
    pub conversions: QueueDepth,
    pub scans: QueueDepth,
    /// Scanning and hashing summed over unpaused sources with work left;
    /// `paused` counts the paused ones.
    pub indexing: IndexingProgress,
}

/// Scan and hash progress of the current scan generation. Files are counted
/// as they are found, so `total()` keeps growing while `scanning` is true.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IndexingProgress {
    /// Files found by this generation's scan with a verified hash.
    pub hashed: u64,
    /// Files waiting for, or being, hashed.
    pub pending: u64,
    /// Bytes the scan found in pending files whose size it recorded.
    pub pending_bytes: u64,
    /// Pending files with a recorded size; older jobs have none.
    pub pending_sized: u64,
    /// Files whose hashing failed permanently.
    pub failed: u64,
    /// A scan is queued or running.
    pub scanning: bool,
    /// Sources (one, for a source summary) whose indexing is paused while
    /// work is left.
    pub paused: u64,
}

impl IndexingProgress {
    #[must_use]
    pub fn total(&self) -> u64 {
        self.hashed + self.pending + self.failed
    }

    #[must_use]
    pub fn has_work(&self) -> bool {
        self.scanning || self.pending > 0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSummary {
    pub id: Uuid,
    pub display_path: String,
    pub online: bool,
    /// Label of the volume holding the source, when known.
    pub volume_label: Option<String>,
    /// Retained locations in this source.
    pub file_copies: u64,
    pub scan_generation: u64,
    pub indexing_paused: bool,
    pub indexing: IndexingProgress,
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
    /// Description, visible tags, and categories after user edits and rules.
    pub annotations: Projection,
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
    let (unique_images, file_copies, offline_images, processed_images): (i64, i64, i64, i64) =
        connection.query_row(
            "SELECT \
             (SELECT COUNT(DISTINCT asset_id) FROM file_locations \
              WHERE availability != 'missing'), \
             (SELECT COUNT(*) FROM file_locations WHERE availability != 'missing'), \
             (SELECT COUNT(*) FROM (SELECT asset_id FROM file_locations \
              WHERE availability != 'missing' GROUP BY asset_id \
              HAVING SUM(availability = 'online') = 0)), \
             (SELECT COUNT(*) FROM content_assets a WHERE a.media_kind = 'processed' \
              AND EXISTS (SELECT 1 FROM file_locations l \
               WHERE l.asset_id = a.id AND l.availability != 'missing'))",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    let unique_images = count(unique_images, "file_locations")?;
    let file_copies = count(file_copies, "file_locations")?;
    Ok(LibraryCounts {
        unique_images,
        file_copies,
        duplicate_copies: file_copies.saturating_sub(unique_images),
        offline_images: count(offline_images, "file_locations")?,
        processed_images: count(processed_images, "content_assets")?,
    })
}

fn queue(connection: &Connection, kind: JobKind) -> Result<QueueDepth, DbError> {
    let (queued, running, failed): (i64, i64, i64) = connection.query_row(
        // One seek per state on `jobs_ready_by_kind`, skipping completed jobs,
        // which outnumber the rest once a library is indexed.
        "SELECT (SELECT COUNT(*) FROM jobs WHERE kind = ?1 AND state = 'queued'), \
         (SELECT COUNT(*) FROM jobs WHERE kind = ?1 AND state = 'running'), \
         (SELECT COUNT(*) FROM jobs WHERE kind = ?1 AND state = 'failed')",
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
    let (sources, offline_sources, orphaned, ready, failed): (i64, i64, i64, i64, i64) = connection
        .query_row(
            "SELECT (SELECT COUNT(*) FROM library_sources), \
         (SELECT COUNT(*) FROM library_sources WHERE availability = 'offline'), \
         (SELECT COUNT(*) FROM content_assets WHERE orphaned_at IS NOT NULL), \
         (SELECT COUNT(*) FROM previews p WHERE p.generator_version = ?1 \
          AND p.status = 'ready' AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = p.asset_id AND l.availability != 'missing')), \
         (SELECT COUNT(*) FROM previews p WHERE p.generator_version = ?1 \
          AND p.status = 'failed' AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = p.asset_id AND l.availability != 'missing'))",
            [PREVIEW_GENERATOR_VERSION],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    Ok(Dashboard {
        counts: library_counts(connection)?,
        sources: count(sources, "library_sources")?,
        offline_sources: count(offline_sources, "library_sources")?,
        orphaned_images: count(orphaned, "content_assets")?,
        previews_ready: count(ready, "previews")?,
        previews_failed: count(failed, "previews")?,
        hashing: queue(connection, JobKind::FullFileHashing)?,
        previews: queue(connection, JobKind::PreviewGeneration)?,
        conversions: queue(connection, JobKind::PreviewConversion)?,
        scans: queue(connection, JobKind::SourceReconciliation)?,
        indexing: self::sources(connection)?
            .iter()
            .map(|source| source.indexing)
            .filter(IndexingProgress::has_work)
            .fold(IndexingProgress::default(), |sum, source| {
                // Paused sources are counted, not summed, so the total shows
                // only work that is moving.
                if source.paused > 0 {
                    return IndexingProgress {
                        paused: sum.paused + source.paused,
                        ..sum
                    };
                }
                IndexingProgress {
                    hashed: sum.hashed + source.hashed,
                    pending: sum.pending + source.pending,
                    pending_bytes: sum.pending_bytes + source.pending_bytes,
                    pending_sized: sum.pending_sized + source.pending_sized,
                    failed: sum.failed + source.failed,
                    scanning: sum.scanning || source.scanning,
                    paused: sum.paused,
                }
            }),
    })
}

pub(crate) fn sources(connection: &Connection) -> Result<Vec<SourceSummary>, DbError> {
    // The job subqueries repeat the `jobs_source_progress` index expressions.
    // Unary `+` drops the columns' affinity so SQLite can match the
    // expressions in that index; without it every refresh scans all jobs.
    let mut statement = connection.prepare(
        "SELECT s.id, s.display_path, s.availability, s.scan_generation, s.indexing_paused, \
         (SELECT COUNT(*) FROM file_locations l \
          WHERE l.source_id = s.id AND l.availability != 'missing'), \
         (SELECT COUNT(*) FROM file_locations l WHERE l.source_id = s.id \
          AND l.last_seen_generation = s.scan_generation AND l.availability != 'missing'), \
         (SELECT COUNT(*) FROM jobs j WHERE j.kind = 'full_file_hashing' \
          AND json_extract(j.payload_json, '$.source_id') = +s.id \
          AND json_extract(j.payload_json, '$.generation') = +s.scan_generation \
          AND j.state IN ('queued', 'running')), \
         (SELECT COUNT(*) FROM jobs j WHERE j.kind = 'full_file_hashing' \
          AND json_extract(j.payload_json, '$.source_id') = +s.id \
          AND json_extract(j.payload_json, '$.generation') = +s.scan_generation \
          AND j.state = 'failed'), \
         EXISTS (SELECT 1 FROM jobs j WHERE j.kind = 'source_reconciliation' \
          AND json_extract(j.payload_json, '$.source_id') = +s.id \
          AND j.state IN ('queued', 'running')), \
         s.volume_label, \
         (SELECT COALESCE(SUM(j.progress_bytes), 0) FROM jobs j \
          WHERE j.kind = 'full_file_hashing' \
          AND json_extract(j.payload_json, '$.source_id') = +s.id \
          AND json_extract(j.payload_json, '$.generation') = +s.scan_generation \
          AND j.state IN ('queued', 'running')), \
         (SELECT COUNT(j.progress_bytes) FROM jobs j \
          WHERE j.kind = 'full_file_hashing' \
          AND json_extract(j.payload_json, '$.source_id') = +s.id \
          AND json_extract(j.payload_json, '$.generation') = +s.scan_generation \
          AND j.state IN ('queued', 'running')) \
         FROM library_sources s ORDER BY s.created_at, s.rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            (
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, bool>(4)?,
            ),
            (
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, bool>(9)?,
            ),
            row.get::<_, Option<String>>(10)?,
            (row.get::<_, i64>(11)?, row.get::<_, i64>(12)?),
        ))
    })?;
    rows.map(|row| {
        let (
            (id, display_path, availability, generation, paused),
            (copies, hashed, pending, failed, scanning),
            volume_label,
            (pending_bytes, pending_sized),
        ) = row?;
        let mut indexing = IndexingProgress {
            hashed: count(hashed, "file_locations")?,
            pending: count(pending, "jobs")?,
            pending_bytes: count(pending_bytes, "jobs.byte_length")?,
            pending_sized: count(pending_sized, "jobs")?,
            failed: count(failed, "jobs")?,
            scanning,
            paused: 0,
        };
        indexing.paused = u64::from(paused && indexing.has_work());
        Ok(SourceSummary {
            id: Uuid::parse_str(&id)?,
            display_path,
            online: availability == "online",
            volume_label,
            file_copies: count(copies, "file_locations")?,
            scan_generation: count(generation, "library_sources.scan_generation")?,
            indexing_paused: paused,
            indexing,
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
    // Projected from the layers so the panel never lags a dirty projection.
    let (layers, _) = load_layers(connection, &asset)?;
    let annotations = project(&layers, &load_vocabulary(connection)?);
    Ok(Some(AssetDetail {
        asset_id,
        content_hash: mochi_core::ContentHash::blake3(digest, byte_length).to_string(),
        byte_length,
        discovered_at,
        locations,
        orphaned,
        orphan_display_path,
        preview: read_preview(connection, asset_id)?,
        metadata: read_raw_metadata(connection, asset_id)?,
        annotations,
    }))
}

#[cfg(test)]
mod tests {
    use mochi_core::CacheRelativePath;
    use mochi_core::preview::{EncodedImage, PreviewOrigin, RawMetadata};

    use mochi_core::annotations::TagOrigin;

    use crate::test_support::{analyze, key, register, strings};
    use crate::{
        Database, LocationAvailability, PreviewRecord, PreviewState, ReadPool, ReadPoolOptions,
        StoredPreviewImage, TagEdits,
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
        assert!(detail.annotations.tags.is_empty());
        assert_eq!(detail.annotations.description, None);
    }

    #[test]
    fn asset_detail_lists_effective_tags_with_origins() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        db.edit_asset_tags(
            asset,
            &TagEdits {
                add: strings(&["buddy"]),
                remove: strings(&["grass"]),
                restore: Vec::new(),
            },
        )
        .unwrap();

        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let detail = pool.get().unwrap().asset_detail(asset).unwrap().unwrap();
        let annotations = detail.annotations;
        let tags: Vec<_> = annotations
            .tags
            .iter()
            .map(|tag| {
                (
                    tag.display.as_str(),
                    tag.origins.iter().copied().collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            tags,
            [
                ("buddy", vec![TagOrigin::User]),
                ("dog", vec![TagOrigin::Ai])
            ]
        );
        assert_eq!(annotations.categories, ["animals"]);
        assert_eq!(annotations.description.as_deref(), Some("A dog on grass."));
        assert!(!annotations.description_edited);
    }

    #[test]
    fn indexing_progress_counts_this_generation_per_source() {
        use mochi_core::{HashRequest, JobKind, LocationRepository};

        use crate::IndexingProgress;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let idle = db.add_source(&key("/idle"), "/idle").unwrap();
        // A file from the previous generation is not part of this scan yet.
        register(&mut db, source, "old.cr3", 9, 0);
        db.enqueue_source_scan(source, 0).unwrap();
        let generation = db.begin_source_scan(source).unwrap();
        register(&mut db, source, "a.cr3", 1, generation);
        register(&mut db, source, "b.cr3", 2, generation);
        for name in ["c.cr3", "d.cr3", "e.cr3"] {
            db.enqueue_hash(
                &HashRequest {
                    source_id: source,
                    relative_path: key(name),
                    display_path: name.to_owned(),
                    generation,
                    byte_length: Some(10),
                },
                0,
            )
            .unwrap();
        }
        let claim = db
            .claim_job_of_kind(JobKind::FullFileHashing, 0, 60)
            .unwrap()
            .unwrap();
        assert!(db.fail_job(&claim, 0, false, "unreadable").unwrap());

        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let expected = IndexingProgress {
            hashed: 2,
            pending: 2,
            pending_bytes: 20,
            pending_sized: 2,
            failed: 1,
            scanning: true,
            paused: 0,
        };
        let sources = pool.get().unwrap().sources().unwrap();
        assert_eq!(sources[0].indexing, expected);
        assert_eq!(sources[0].indexing.total(), 5);
        assert_eq!(sources[1].id, idle);
        assert!(!sources[1].indexing.has_work());
        // Sources without work are left out of the library-wide sum.
        assert_eq!(pool.get().unwrap().dashboard().unwrap().indexing, expected);

        db.set_source_indexing_paused(source, true).unwrap();
        let reader = pool.get().unwrap();
        let sources = reader.sources().unwrap();
        assert!(sources[0].indexing_paused);
        assert_eq!(sources[0].indexing.paused, 1);
        assert_eq!(
            reader.dashboard().unwrap().indexing,
            IndexingProgress {
                paused: 1,
                ..IndexingProgress::default()
            }
        );
    }

    #[test]
    fn pending_bytes_are_summed_from_the_progress_index() {
        use mochi_core::{HashRequest, LocationRepository};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        db.enqueue_source_scan(source, 0).unwrap();
        let generation = db.begin_source_scan(source).unwrap();
        const FILES: u64 = 20_000;
        for index in 0..FILES {
            let name = format!("{index}.arw");
            db.enqueue_hash(
                &HashRequest {
                    source_id: source,
                    relative_path: key(&name),
                    display_path: name,
                    generation,
                    // One request from before sizes were recorded.
                    byte_length: (index > 0).then_some(25_000_000),
                },
                0,
            )
            .unwrap();
        }
        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let reader = pool.get().unwrap();
        let started = std::time::Instant::now();
        let progress = reader.sources().unwrap()[0].indexing;
        let elapsed = started.elapsed();
        assert_eq!(progress.pending, FILES);
        assert_eq!(progress.pending_sized, FILES - 1);
        assert_eq!(progress.pending_bytes, (FILES - 1) * 25_000_000);
        // Generous for slow CI; the covering index keeps this to milliseconds.
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "{elapsed:?}"
        );

        // Every job subquery must search a per-source index; a scan of all
        // jobs costs tens of milliseconds per refresh at this queue size.
        let sql = include_str!("views.rs");
        let start = sql.find("\"SELECT s.id, s.display_path").unwrap();
        let end = sql[start..].find("s.rowid\"").unwrap();
        let query = sql[start + 1..start + end + 7].replace("\\\n", "");
        let plan: Vec<String> = db
            .connection
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let jobs: Vec<_> = plan.iter().filter(|step| step.contains(" j ")).collect();
        assert_eq!(jobs.len(), 5, "{plan:#?}");
        assert!(
            jobs.iter()
                .all(|step| step.contains("INDEX jobs_source_")
                    && step.contains("(kind=? AND <expr>=?")),
            "{plan:#?}"
        );
    }
}
