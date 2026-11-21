//! Keyset-paginated library browsing (implementation plan §3.1 and §3.4).
//!
//! Pages are ordered by `(discovered_at, id)`. Both columns are immutable once
//! an asset exists, so a cursor stays valid while the writer inserts, relinks,
//! or orphans other assets: a page never repeats or skips an asset that was
//! browsable throughout. Only logical images with at least one retained
//! location are listed, matching the "unique images" statistic.

use mochi_core::preview::PREVIEW_GENERATOR_VERSION;
use rusqlite::{Connection, OptionalExtension, named_params};
use uuid::Uuid;

use crate::DbError;

/// Largest page returned by one browse call; larger requests are clamped.
pub const MAX_BROWSE_PAGE: u32 = 200;

/// Position after the last asset of a page. Discovery-ordered pages use
/// `discovered_at`; the Processed section, ordered by capture time, uses
/// `taken_at` (ADR 0034). Both are always filled.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetCursor {
    pub discovered_at: String,
    pub taken_at: i64,
    pub asset_id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetAvailability {
    /// At least one retained location is online.
    Online,
    /// Every retained location is offline.
    Offline,
}

#[derive(Debug, Eq, PartialEq)]
pub struct LibraryAsset {
    pub asset_id: Uuid,
    /// UTC timestamp in the schema's fixed-width ISO 8601 form.
    pub discovered_at: String,
    pub byte_length: u64,
    /// Retained locations, including hard links and offline copies.
    pub file_copies: u64,
    pub availability: AssetAvailability,
    /// Relative path of one retained copy, preferring an online one.
    pub display_path: String,
    pub preview: PreviewState,
    pub orphaned: bool,
    /// Capture time, or the original's modification time until the capture
    /// time is known; seconds since the Unix epoch.
    pub taken_at: i64,
}

/// Whether the current generator has produced this asset's preview.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewState {
    Pending,
    Ready,
    Failed,
}

impl LibraryAsset {
    pub fn cursor(&self) -> AssetCursor {
        AssetCursor {
            discovered_at: self.discovered_at.clone(),
            taken_at: self.taken_at,
            asset_id: self.asset_id,
        }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct AssetPage {
    pub assets: Vec<LibraryAsset>,
    /// Cursor for the following page, or `None` after the last page.
    pub next: Option<AssetCursor>,
    /// Every matching asset, counted only for the first page so a browser
    /// can size its scroll range before the remaining pages load.
    pub total: Option<u64>,
}

macro_rules! browse_sql {
    ($keyset:literal, $limit:literal) => {
        concat!(
            "SELECT a.id, a.discovered_at, a.byte_length, \
             (SELECT COUNT(*) FROM file_locations l \
              WHERE l.asset_id = a.id AND l.availability != 'missing'), \
             EXISTS (SELECT 1 FROM file_locations l \
              WHERE l.asset_id = a.id AND l.availability = 'online'), \
             COALESCE((SELECT l.relative_display_path FROM file_locations l \
              WHERE l.asset_id = a.id AND l.availability != 'missing' \
              ORDER BY l.availability = 'online' DESC, l.rowid LIMIT 1), \
              (SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id ORDER BY l.rowid LIMIT 1), a.orphan_display_path, ''), \
             (SELECT p.status FROM previews p \
              WHERE p.asset_id = a.id AND p.generator_version = :generator), a.orphaned_at IS NOT NULL, a.taken_at \
             FROM content_assets a \
             WHERE EXISTS (SELECT 1 FROM file_locations l \
              WHERE l.asset_id = a.id AND l.availability != 'missing')",
            $keyset,
            " ORDER BY a.discovered_at, a.id LIMIT ",
            $limit
        )
    };
}

const COUNT: &str = "SELECT COUNT(*) FROM content_assets a \
     WHERE EXISTS (SELECT 1 FROM file_locations l \
      WHERE l.asset_id = a.id AND l.availability != 'missing')";
const FIRST_PAGE: &str = browse_sql!("", ":fetch");
const NEXT_PAGE: &str = browse_sql!(
    " AND (a.discovered_at, a.id) > (:discovered_at, :asset_id)",
    ":fetch"
);

pub(crate) type BrowseRow = (
    String,
    String,
    i64,
    i64,
    bool,
    String,
    Option<String>,
    bool,
    i64,
);

fn browse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrowseRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

/// One page of browsable assets after `after`. `limit` is clamped to
/// `1..=MAX_BROWSE_PAGE`; one extra row is read to detect the last page.
pub(crate) fn browse_assets(
    connection: &Connection,
    after: Option<&AssetCursor>,
    limit: u32,
) -> Result<AssetPage, DbError> {
    let limit = limit.clamp(1, MAX_BROWSE_PAGE);
    let fetch = i64::from(limit) + 1;
    let rows: Vec<BrowseRow> = match after {
        None => connection
            .prepare_cached(FIRST_PAGE)?
            .query_map(
                named_params! {":fetch": fetch, ":generator": PREVIEW_GENERATOR_VERSION},
                browse_row,
            )?
            .collect::<Result<_, _>>()?,
        Some(cursor) => connection
            .prepare_cached(NEXT_PAGE)?
            .query_map(
                named_params! {
                    ":discovered_at": cursor.discovered_at,
                    ":asset_id": cursor.asset_id.to_string(),
                    ":fetch": fetch,
                    ":generator": PREVIEW_GENERATOR_VERSION,
                },
                browse_row,
            )?
            .collect::<Result<_, _>>()?,
    };
    let has_more = rows.len() > limit as usize;
    let total = match after {
        None => Some(
            connection
                .prepare_cached(COUNT)?
                .query_row([], |r| r.get(0))?,
        ),
        Some(_) => None,
    };
    let assets = rows
        .into_iter()
        .take(limit as usize)
        .map(library_asset)
        .collect::<Result<Vec<_>, _>>()?;
    let next = if has_more {
        assets.last().map(LibraryAsset::cursor)
    } else {
        None
    };
    Ok(AssetPage {
        assets,
        next,
        total,
    })
}

const ASSET_BY_ID: &str = "SELECT a.id, a.discovered_at, a.byte_length, \
     (SELECT COUNT(*) FROM file_locations l \
      WHERE l.asset_id = a.id AND l.availability != 'missing'), \
     EXISTS (SELECT 1 FROM file_locations l \
      WHERE l.asset_id = a.id AND l.availability = 'online'), \
     COALESCE((SELECT l.relative_display_path FROM file_locations l \
      WHERE l.asset_id = a.id AND l.availability != 'missing' \
      ORDER BY l.availability = 'online' DESC, l.rowid LIMIT 1), \
      (SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id ORDER BY l.rowid LIMIT 1), a.orphan_display_path, ''), \
     (SELECT p.status FROM previews p \
      WHERE p.asset_id = a.id AND p.generator_version = :generator), a.orphaned_at IS NOT NULL, a.taken_at \
     FROM content_assets a WHERE a.id = :asset_id";

/// Library tiles for `ids`, in the given order. Unknown ids are skipped;
/// at most [`MAX_BROWSE_PAGE`] are read.
pub(crate) fn library_assets(
    connection: &Connection,
    ids: &[Uuid],
) -> Result<Vec<LibraryAsset>, DbError> {
    let mut statement = connection.prepare_cached(ASSET_BY_ID)?;
    let mut assets = Vec::new();
    for id in ids.iter().take(MAX_BROWSE_PAGE as usize) {
        let row = statement
            .query_row(
                named_params! {":asset_id": id.to_string(), ":generator": PREVIEW_GENERATOR_VERSION},
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()?;
        if let Some(row) = row {
            assets.push(library_asset(row)?);
        }
    }
    Ok(assets)
}

pub(crate) fn library_asset(row: BrowseRow) -> Result<LibraryAsset, DbError> {
    let (id, discovered_at, byte_length, copies, online, display_path, preview, orphaned, taken_at) =
        row;
    Ok(LibraryAsset {
        asset_id: Uuid::parse_str(&id)?,
        discovered_at,
        byte_length: u64::try_from(byte_length)
            .map_err(|_| DbError::InvalidStoredValue("content_assets.byte_length"))?,
        file_copies: u64::try_from(copies)
            .map_err(|_| DbError::InvalidStoredValue("file_locations"))?,
        availability: if online {
            AssetAvailability::Online
        } else {
            AssetAvailability::Offline
        },
        display_path,
        orphaned,
        taken_at,
        preview: match preview.as_deref() {
            None => PreviewState::Pending,
            Some("ready") => PreviewState::Ready,
            Some("failed") => PreviewState::Failed,
            Some(_) => return Err(DbError::InvalidStoredValue("previews.status")),
        },
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use uuid::Uuid;

    use crate::Database;
    use crate::test_support::{key, register};

    use super::{AssetAvailability, AssetCursor, MAX_BROWSE_PAGE, browse_assets};

    fn set_discovered_at(database: &Database, asset: Uuid, timestamp: &str) {
        database
            .connection
            .execute(
                "UPDATE content_assets SET discovered_at = ?2 WHERE id = ?1",
                params![asset.to_string(), timestamp],
            )
            .unwrap();
    }

    fn browse_all(database: &Database, limit: u32) -> (Vec<Uuid>, usize) {
        let mut cursor: Option<AssetCursor> = None;
        let mut seen = Vec::new();
        let mut pages = 0;
        loop {
            let page = browse_assets(&database.connection, cursor.as_ref(), limit).unwrap();
            pages += 1;
            assert!(page.assets.len() <= limit as usize);
            seen.extend(page.assets.iter().map(|asset| asset.asset_id));
            match page.next {
                Some(next) => cursor = Some(next),
                None => return (seen, pages),
            }
        }
    }

    #[test]
    fn pages_follow_discovery_time_then_id_across_timestamp_ties() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let timestamps = [
            "2026-01-02T00:00:00.000Z",
            "2026-01-01T00:00:00.000Z",
            "2026-01-01T00:00:00.000Z",
            "2026-01-01T00:00:00.000Z",
            "2026-01-03T00:00:00.000Z",
            "2026-01-02T00:00:00.000Z",
            "2026-01-01T00:00:00.000Z",
        ];
        let mut expected = Vec::new();
        for (index, timestamp) in timestamps.iter().enumerate() {
            let asset = register(
                &mut database,
                source,
                &format!("{index}.raw"),
                index as u8 + 1,
                0,
            );
            set_discovered_at(&database, asset, timestamp);
            expected.push((*timestamp, asset.to_string(), asset));
        }
        expected.sort();
        let expected: Vec<Uuid> = expected.into_iter().map(|(_, _, asset)| asset).collect();

        for limit in [1, 2, 3, 7, 50] {
            let (seen, pages) = browse_all(&database, limit);
            assert_eq!(seen, expected, "limit {limit}");
            assert_eq!(pages, expected.len().div_ceil(limit as usize).max(1));
        }
    }

    #[test]
    fn cursor_is_stable_when_assets_are_inserted_before_it() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let mut assets = Vec::new();
        for index in 0..4u8 {
            let asset = register(&mut database, source, &format!("{index}.raw"), index + 1, 0);
            set_discovered_at(&database, asset, "2026-01-01T00:00:00.000Z");
            assets.push(asset);
        }
        assets.sort_by_key(Uuid::to_string);

        let first = browse_assets(&database.connection, None, 2).unwrap();
        let ids: Vec<Uuid> = first.assets.iter().map(|asset| asset.asset_id).collect();
        assert_eq!(ids, assets[..2].to_vec());

        // An earlier discovery would shift an OFFSET page; the keyset page does not move.
        let earlier = register(&mut database, source, "earlier.raw", 9, 0);
        set_discovered_at(&database, earlier, "2025-12-31T00:00:00.000Z");
        let second = browse_assets(&database.connection, first.next.as_ref(), 2).unwrap();
        let ids: Vec<Uuid> = second.assets.iter().map(|asset| asset.asset_id).collect();
        assert_eq!(ids, assets[2..].to_vec());
        assert_eq!(second.next, None);
    }

    #[test]
    fn page_size_is_clamped_to_its_bounds() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        for index in 0..=MAX_BROWSE_PAGE {
            let digest = u8::try_from(index).unwrap();
            register(&mut database, source, &format!("{index}.raw"), digest, 0);
        }
        let zero = browse_assets(&database.connection, None, 0).unwrap();
        assert_eq!(zero.assets.len(), 1);
        assert!(zero.next.is_some());

        let huge = browse_assets(&database.connection, None, u32::MAX).unwrap();
        assert_eq!(huge.assets.len(), MAX_BROWSE_PAGE as usize);
        let rest = browse_assets(&database.connection, huge.next.as_ref(), u32::MAX).unwrap();
        assert_eq!(rest.assets.len(), 1);
        assert_eq!(rest.next, None);
    }

    #[test]
    fn orphaned_and_locationless_assets_are_hidden_and_offline_assets_remain() {
        let mut database = Database::open_in_memory_for_tests();
        let internal = database.add_source(&key("/photos"), "/photos").unwrap();
        let external = database
            .add_source(&key("/media/disk"), "/media/disk")
            .unwrap();
        let gone = register(&mut database, internal, "gone.raw", 2, 0);
        let scan = database.begin_source_scan(internal).unwrap();
        let shared = register(&mut database, internal, "a.raw", 1, scan);
        register(&mut database, internal, "copy-of-a.raw", 1, scan);
        database.finish_source_scan(internal, scan).unwrap();
        let offline = register(&mut database, external, "d.raw", 3, 0);
        database.mark_source_offline(external).unwrap();
        database
            .connection
            .execute(
                "INSERT INTO content_assets(id, hash_algorithm, content_hash, byte_length) \
                 VALUES (?1, 'blake3', zeroblob(32), 1)",
                [Uuid::new_v4().to_string()],
            )
            .unwrap();

        let page = browse_assets(&database.connection, None, 50).unwrap();
        let listed: Vec<_> = page
            .assets
            .iter()
            .map(|asset| (asset.asset_id, asset.file_copies, asset.availability))
            .collect();
        assert_eq!(listed.len(), 2);
        assert!(listed.contains(&(shared, 2, AssetAvailability::Online)));
        assert!(listed.contains(&(offline, 1, AssetAvailability::Offline)));
        assert!(!listed.iter().any(|(asset, _, _)| *asset == gone));
        assert_eq!(page.next, None);
        assert_eq!(
            database.counts().unwrap().unique_images,
            page.assets.len() as u64
        );

        // A matching location reappearing makes the orphan browsable again.
        let rescan = database.begin_source_scan(internal).unwrap();
        assert_eq!(
            register(&mut database, internal, "gone.raw", 2, rescan),
            gone
        );
        let page = browse_assets(&database.connection, None, 50).unwrap();
        assert!(page.assets.iter().any(|asset| asset.asset_id == gone));
    }
}
