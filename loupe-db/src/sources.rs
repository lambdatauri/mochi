//! Library source records and source-scan scheduling.

use loupe_core::{JobKind, PathKey};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::{Database, DbError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceRemovalMode {
    DeleteIndex,
    KeepOrphans,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SourceRemovalImpact {
    pub file_copies: u64,
    pub images_only_here: u64,
    pub images_also_elsewhere: u64,
    pub analyzed_only_here: u64,
    pub in_groups_only_here: u64,
    pub edited_only_here: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RemovedSource {
    pub removed_locations: u64,
    pub orphaned_images: u64,
    pub deleted_images: u64,
    pub cache_paths: Vec<String>,
}

pub(crate) fn removal_impact(
    connection: &rusqlite::Connection,
    id: Uuid,
) -> Result<SourceRemovalImpact, DbError> {
    let source = id.to_string();
    let found: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM library_sources WHERE id = ?1)",
        [&source],
        |row| row.get(0),
    )?;
    if !found {
        return Err(DbError::UnknownSource);
    }
    let (copies, only, elsewhere, analyzed, groups, edited): (i64, i64, i64, i64, i64, i64) = connection.query_row(
        "SELECT COUNT(*), COUNT(DISTINCT CASE WHEN NOT EXISTS (SELECT 1 FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id != ?1) THEN l.asset_id END), COUNT(DISTINCT CASE WHEN EXISTS (SELECT 1 FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id != ?1) THEN l.asset_id END), COUNT(DISTINCT CASE WHEN NOT EXISTS (SELECT 1 FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id != ?1) AND EXISTS (SELECT 1 FROM analyses a WHERE a.asset_id = l.asset_id) THEN l.asset_id END), COUNT(DISTINCT CASE WHEN NOT EXISTS (SELECT 1 FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id != ?1) AND EXISTS (SELECT 1 FROM asset_group_members g WHERE g.asset_id = l.asset_id) THEN l.asset_id END), COUNT(DISTINCT CASE WHEN NOT EXISTS (SELECT 1 FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id != ?1) AND (EXISTS (SELECT 1 FROM asset_description_overrides e WHERE e.asset_id = l.asset_id) OR EXISTS (SELECT 1 FROM asset_tag_edits e WHERE e.asset_id = l.asset_id) OR EXISTS (SELECT 1 FROM asset_category_edits e WHERE e.asset_id = l.asset_id)) THEN l.asset_id END) FROM file_locations l WHERE l.source_id = ?1",
        [&source], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))?;
    Ok(SourceRemovalImpact {
        file_copies: copies as u64,
        images_only_here: only as u64,
        images_also_elsewhere: elsewhere as u64,
        analyzed_only_here: analyzed as u64,
        in_groups_only_here: groups as u64,
        edited_only_here: edited as u64,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceRecord {
    pub id: Uuid,
    /// Lossless native encoding of the canonical source root.
    pub path_key: PathKey,
    pub display_path: String,
    pub online: bool,
}

/// Result of [`Database::add_source_unless_overlapping`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceAddition {
    Added(Uuid),
    /// The same root is already a source.
    AlreadyPresent(Uuid),
    /// The root contains, or is contained by, this existing source.
    Overlaps(Uuid),
}

impl Database {
    pub fn source_removal_impact(&self, id: Uuid) -> Result<SourceRemovalImpact, DbError> {
        removal_impact(&self.connection, id)
    }

    pub fn remove_source(
        &mut self,
        id: Uuid,
        mode: SourceRemovalMode,
    ) -> Result<RemovedSource, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = id.to_string();
        let found: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM library_sources WHERE id = ?1)",
            [&source],
            |row| row.get(0),
        )?;
        if !found {
            return Err(DbError::UnknownSource);
        }
        let affected: Vec<(String, String)> = {
            let mut statement = transaction.prepare("SELECT l.asset_id, l.relative_display_path FROM file_locations l WHERE l.source_id = ?1 AND l.rowid = (SELECT MIN(x.rowid) FROM file_locations x WHERE x.asset_id = l.asset_id AND x.source_id = ?1) ORDER BY l.rowid")?;
            statement
                .query_map([&source], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let removed_locations = transaction.query_row(
            "SELECT COUNT(*) FROM file_locations WHERE source_id = ?1",
            [&source],
            |row| row.get::<_, i64>(0),
        )? as u64;
        transaction.execute("UPDATE jobs SET state = 'cancelled', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE state = 'queued' AND json_extract(payload_json, '$.source_id') = ?1", [&source])?;
        transaction.execute("DELETE FROM file_locations WHERE source_id = ?1", [&source])?;
        transaction.execute("DELETE FROM library_sources WHERE id = ?1", [&source])?;
        let mut result = RemovedSource {
            removed_locations,
            ..RemovedSource::default()
        };
        let vocabulary = crate::annotations::load_vocabulary(&transaction)?;
        for (asset, display_path) in affected {
            let has_location: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_locations WHERE asset_id = ?1)",
                [&asset],
                |row| row.get(0),
            )?;
            match mode {
                SourceRemovalMode::DeleteIndex if !has_location => {
                    let paths: Vec<(Option<String>, Option<String>)> = {
                        let mut statement = transaction.prepare(
                            "SELECT preview_path, thumbnail_path FROM previews WHERE asset_id = ?1",
                        )?;
                        statement
                            .query_map([&asset], |row| Ok((row.get(0)?, row.get(1)?)))?
                            .collect::<Result<_, _>>()?
                    };
                    for (preview, thumbnail) in paths {
                        result.cache_paths.extend(preview);
                        result.cache_paths.extend(thumbnail);
                    }
                    transaction.execute("UPDATE jobs SET state = 'cancelled', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE state = 'queued' AND json_extract(payload_json, '$.asset_id') = ?1", [&asset])?;
                    transaction.execute("DELETE FROM content_assets WHERE id = ?1", [&asset])?;
                    result.deleted_images += 1;
                }
                // Kept assets lose this path; lone ones become orphans.
                _ => {
                    if crate::reconcile::orphan_if_unretained(&transaction, &asset)? {
                        result.orphaned_images += 1;
                        transaction.execute(
                            "UPDATE content_assets SET orphan_display_path = ?2 WHERE id = ?1",
                            params![asset, display_path],
                        )?;
                    }
                    crate::annotations::write_projection(&transaction, &asset, &vocabulary)?;
                }
            }
        }
        transaction.commit()?;
        Ok(result)
    }

    /// Every library source in creation order.
    pub fn list_sources(&self) -> Result<Vec<SourceRecord>, DbError> {
        let mut statement = self.connection.prepare(
            "SELECT id, path_key, display_path, availability FROM library_sources \
             ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], source_row)?;
        rows.map(|row| row.map_err(DbError::from).and_then(|record| record))
            .collect()
    }

    pub fn source(&self, id: Uuid) -> Result<Option<SourceRecord>, DbError> {
        self.connection
            .query_row(
                "SELECT id, path_key, display_path, availability FROM library_sources \
                 WHERE id = ?1",
                [id.to_string()],
                source_row,
            )
            .optional()?
            .transpose()
    }

    /// Pause or resume scanning and hashing of one source. Queued jobs stay
    /// queued and are skipped by claims until the source is resumed.
    pub fn set_source_indexing_paused(&mut self, id: Uuid, paused: bool) -> Result<(), DbError> {
        let changed = self.connection.execute(
            "UPDATE library_sources SET indexing_paused = ?2, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
            params![id.to_string(), paused],
        )?;
        if changed == 0 {
            return Err(DbError::UnknownSource);
        }
        Ok(())
    }

    /// False for unknown sources, whose jobs finish without work.
    pub fn source_indexing_paused(&self, id: Uuid) -> Result<bool, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT indexing_paused FROM library_sources WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Add a source root unless it equals or overlaps an existing one.
    ///
    /// `overlaps` compares two path keys; path semantics belong to the platform
    /// adapter, so the caller supplies them. The check and the insert run in
    /// one immediate transaction, so two additions cannot both pass the check.
    pub fn add_source_unless_overlapping(
        &mut self,
        path_key: &PathKey,
        display_path: &str,
        overlaps: &dyn Fn(&PathKey, &PathKey) -> bool,
    ) -> Result<SourceAddition, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut statement =
                transaction.prepare("SELECT id, path_key FROM library_sources ORDER BY rowid")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id = Uuid::parse_str(&row.get::<_, String>(0)?)?;
                let existing = PathKey::from_bytes(row.get::<_, Vec<u8>>(1)?);
                if existing == *path_key {
                    return Ok(SourceAddition::AlreadyPresent(id));
                }
                if overlaps(&existing, path_key) {
                    return Ok(SourceAddition::Overlaps(id));
                }
            }
        }
        let id = Uuid::new_v4();
        transaction.execute(
            "INSERT INTO library_sources(id, path_key, display_path) VALUES (?1, ?2, ?3)",
            params![id.to_string(), path_key.as_bytes(), display_path],
        )?;
        transaction.commit()?;
        Ok(SourceAddition::Added(id))
    }

    /// Persist a reconciliation job for `source_id`. Requests made before the
    /// queued scan begins share one job; a request made after it began gets a
    /// new job, because the running walk may already have passed new files.
    pub fn enqueue_source_scan(&mut self, source_id: Uuid, now: i64) -> Result<Uuid, DbError> {
        let generation: Option<i64> = self
            .connection
            .query_row(
                "SELECT scan_generation FROM library_sources WHERE id = ?1",
                [source_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let generation = generation.ok_or(DbError::UnknownSource)?;
        let key = format!(
            "{}:{source_id}:{generation}",
            JobKind::SourceReconciliation.as_str()
        );
        let payload = serde_json::json!({ "source_id": source_id.to_string() }).to_string();
        self.enqueue_job(JobKind::SourceReconciliation, &key, &payload, now)
    }
}

/// Decode the payload of a claimed `source_reconciliation` job.
pub fn scan_source_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        source_id: String,
    }

    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.source_id)?)
}

fn source_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<SourceRecord, DbError>> {
    let id: String = row.get(0)?;
    let path_key: Vec<u8> = row.get(1)?;
    let display_path: String = row.get(2)?;
    let availability: String = row.get(3)?;
    Ok((|| {
        let online = match availability.as_str() {
            "online" => true,
            "offline" => false,
            _ => return Err(DbError::InvalidStoredValue("library_sources.availability")),
        };
        Ok(SourceRecord {
            id: Uuid::parse_str(&id)?,
            path_key: PathKey::from_bytes(path_key),
            display_path,
            online,
        })
    })())
}

#[cfg(test)]
mod tests {
    use crate::test_support::{analyze, register};
    use crate::{LibraryFilter, SourceRemovalMode};
    use loupe_core::JobState;
    use loupe_core::LocationRepository;
    use loupe_core::{JobKind, PathKey};
    use rusqlite::OptionalExtension;

    use super::{SourceAddition, scan_source_from_payload};
    use crate::Database;

    fn key(value: &str) -> PathKey {
        PathKey::from_bytes(value.as_bytes().to_vec())
    }

    /// Byte-prefix overlap on `/`-separated test keys.
    fn prefix_overlap(first: &PathKey, second: &PathKey) -> bool {
        let within = |path: &[u8], ancestor: &[u8]| {
            path.starts_with(ancestor)
                && (path.len() == ancestor.len()
                    || ancestor.ends_with(b"/")
                    || path[ancestor.len()] == b'/')
        };
        within(first.as_bytes(), second.as_bytes()) || within(second.as_bytes(), first.as_bytes())
    }

    #[test]
    fn overlapping_roots_are_rejected_and_repeats_are_idempotent() {
        let mut db = Database::open_in_memory_for_tests();
        let SourceAddition::Added(photos) = db
            .add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
            .unwrap()
        else {
            panic!("first source must be added");
        };
        assert_eq!(
            db.add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
                .unwrap(),
            SourceAddition::AlreadyPresent(photos)
        );
        for overlapping in ["/photos/2026", "/"] {
            assert_eq!(
                db.add_source_unless_overlapping(&key(overlapping), overlapping, &prefix_overlap)
                    .unwrap(),
                SourceAddition::Overlaps(photos),
                "{overlapping}"
            );
        }
        assert!(matches!(
            db.add_source_unless_overlapping(&key("/photos-archive"), "a", &prefix_overlap)
                .unwrap(),
            SourceAddition::Added(_)
        ));
        let sources = db.list_sources().unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].id, photos);
        assert!(sources[0].online);
        assert_eq!(db.source(photos).unwrap().unwrap().path_key, key("/photos"));
        assert_eq!(db.source(uuid::Uuid::new_v4()).unwrap(), None);
    }

    #[test]
    fn scan_requests_coalesce_until_the_scan_begins() {
        let mut db = Database::open_in_memory_for_tests();
        let SourceAddition::Added(source) = db
            .add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
            .unwrap()
        else {
            panic!("source must be added");
        };
        let first = db.enqueue_source_scan(source, 0).unwrap();
        assert_eq!(db.enqueue_source_scan(source, 5).unwrap(), first);
        let claim = db
            .claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
            .unwrap()
            .unwrap();
        assert_eq!(
            scan_source_from_payload(&claim.payload_json).unwrap(),
            source
        );
        db.begin_source_scan(source).unwrap();
        assert_ne!(db.enqueue_source_scan(source, 6).unwrap(), first);
        assert!(matches!(
            db.enqueue_source_scan(uuid::Uuid::new_v4(), 0),
            Err(crate::DbError::UnknownSource)
        ));
    }

    #[test]
    fn delete_index_purges_only_locationless_assets_and_cancels_jobs() {
        let mut db = Database::open_in_memory_for_tests();
        let first = db.add_source(&key("/first"), "/first").unwrap();
        let second = db.add_source(&key("/second"), "/second").unwrap();
        let lone = register(&mut db, first, "lone.raw", 1, 0);
        let shared = register(&mut db, first, "removed.raw", 2, 0);
        assert_eq!(shared, register(&mut db, second, "kept.raw", 2, 0));
        analyze(&mut db, lone, &["forest"], &["nature"]);
        db.set_description_override(lone, "edited").unwrap();
        db.connection.execute("INSERT INTO previews(asset_id,generator_version,status,origin,preview_path,preview_sha256,thumbnail_path,thumbnail_sha256) VALUES (?1,'v','ready','embedded','previews/v/a.jpg',?2,'previews/v/a.thumb.jpg',?2)", rusqlite::params![lone.to_string(), "0".repeat(64)]).unwrap();
        let group = db.create_group("Favorites", &[lone], &[]).unwrap();
        let source_job = db.enqueue_source_scan(first, 0).unwrap();
        let asset_job = db
            .enqueue_job(
                JobKind::AiAnalysis,
                "test-purge",
                &format!(r#"{{"asset_id":"{lone}"}}"#),
                0,
            )
            .unwrap();
        let impact = db.source_removal_impact(first).unwrap();
        assert_eq!(
            (
                impact.file_copies,
                impact.images_only_here,
                impact.images_also_elsewhere,
                impact.analyzed_only_here,
                impact.in_groups_only_here,
                impact.edited_only_here
            ),
            (2, 1, 1, 1, 1, 1)
        );
        let removed = db
            .remove_source(first, SourceRemovalMode::DeleteIndex)
            .unwrap();
        assert_eq!(
            (
                removed.removed_locations,
                removed.deleted_images,
                removed.orphaned_images
            ),
            (2, 1, 0)
        );
        assert_eq!(
            removed.cache_paths,
            ["previews/v/a.jpg", "previews/v/a.thumb.jpg"]
        );
        assert_eq!(db.job_state(source_job).unwrap(), Some(JobState::Cancelled));
        assert_eq!(db.job_state(asset_job).unwrap(), Some(JobState::Cancelled));
        assert!(
            db.connection
                .query_row(
                    "SELECT 1 FROM content_assets WHERE id = ?1",
                    [lone.to_string()],
                    |_| Ok(())
                )
                .optional()
                .unwrap()
                .is_none()
        );
        assert!(db.search_document_id(lone).unwrap().is_none());
        assert!(db.search_assets("removed", None, 10).unwrap().is_empty());
        assert_eq!(db.search_assets("kept", None, 10).unwrap().len(), 1);
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM asset_group_members WHERE group_id = ?1",
                    [group.to_string()],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert!(matches!(
            db.remove_source(first, SourceRemovalMode::DeleteIndex),
            Err(crate::DbError::UnknownSource)
        ));
        assert!(matches!(
            db.source_removal_impact(first),
            Err(crate::DbError::UnknownSource)
        ));
        let request = loupe_core::HashedLocation {
            source_id: first,
            relative_path: &key("late.raw"),
            display_path: "late.raw",
            hash: loupe_core::ContentHash::blake3([9; 32], 12),
            fingerprint: &crate::test_support::fingerprint(None, 12, crate::test_support::time(1)),
            generation: 0,
        };
        assert!(matches!(
            db.register_hashed_location(&request),
            Err(crate::DbError::UnknownSource)
        ));
        assert!(matches!(
            LocationRepository::enqueue_hash(
                &mut db,
                &loupe_core::HashRequest {
                    source_id: first,
                    relative_path: key("late.raw"),
                    display_path: "late.raw".into(),
                    generation: 0,
                },
                0
            ),
            Err(crate::DbError::UnknownSource)
        ));
    }

    #[test]
    fn keep_orphans_preserves_layers_and_reassociates_by_hash() {
        let mut db = Database::open_in_memory_for_tests();
        let first = db.add_source(&key("/first"), "/first").unwrap();
        let asset = register(&mut db, first, "folder/old.raw", 7, 0);
        analyze(&mut db, asset, &["forest"], &["nature"]);
        db.set_description_override(asset, "my edit").unwrap();
        let group = db.create_group("Favorites", &[asset], &[]).unwrap();
        let removed = db
            .remove_source(first, SourceRemovalMode::KeepOrphans)
            .unwrap();
        assert_eq!((removed.orphaned_images, removed.deleted_images), (1, 0));
        let (orphaned, path): (bool, String) = db.connection.query_row("SELECT orphaned_at IS NOT NULL, orphan_display_path FROM content_assets WHERE id = ?1", [asset.to_string()], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(orphaned);
        assert_eq!(path, "folder/old.raw");
        assert!(db.search_assets("forest", None, 10).unwrap().is_empty());
        let filter = LibraryFilter {
            include_orphaned: true,
            query: Some("forest".into()),
            ..LibraryFilter::default()
        };
        let page = crate::filter::filtered_asset_page(&db.connection, &filter, None, 10).unwrap();
        assert_eq!(page.assets.len(), 1);
        assert_eq!(page.assets[0].display_path, "folder/old.raw");
        assert!(page.assets[0].orphaned);
        assert_eq!(
            crate::facets::library_facets(&db.connection, &filter)
                .unwrap()
                .categories[0]
                .id,
            "nature"
        );
        assert_eq!(
            crate::views::dashboard(&db.connection)
                .unwrap()
                .orphaned_images,
            1
        );
        let second = db.add_source(&key("/second"), "/second").unwrap();
        assert_eq!(register(&mut db, second, "new.raw", 7, 0), asset);
        let (orphaned, path): (bool, Option<String>) = db.connection.query_row("SELECT orphaned_at IS NOT NULL, orphan_display_path FROM content_assets WHERE id = ?1", [asset.to_string()], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(!orphaned);
        assert_eq!(path, None);
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM analyses WHERE asset_id = ?1",
                    [asset.to_string()],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT description FROM asset_description_overrides WHERE asset_id = ?1",
                    [asset.to_string()],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "my edit"
        );
        assert_eq!(db.connection.query_row("SELECT COUNT(*) FROM asset_group_members WHERE group_id = ?1 AND asset_id = ?2", rusqlite::params![group.to_string(), asset.to_string()], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }
}
