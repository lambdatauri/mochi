//! Reads behind the Duplicates view (ADR 0020): logical images with more
//! than one retained location, and where each copy is. Loupe only reports
//! duplicates; it never deletes or moves a file.

use rusqlite::{Connection, named_params};
use uuid::Uuid;

use crate::browse::{AssetCursor, LibraryAsset, MAX_BROWSE_PAGE, library_assets};
use crate::views::LocationAvailability;
use crate::{DbError, PooledReader};

/// How much the library's duplicates add up to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DuplicateSummary {
    /// Logical images with more than one retained location.
    pub images: u64,
    /// Retained locations beyond the first of each image, hard links included.
    pub extra_copies: u64,
    /// Disk space the extra copies take; hard links take none.
    pub extra_bytes: u64,
}

/// One retained location of a duplicated image.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DuplicateLocation {
    pub source_display_path: String,
    pub relative_display_path: String,
    pub availability: LocationAvailability,
    /// Another listed location is the same file on disk.
    pub hard_link: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub struct DuplicateImage {
    pub asset: LibraryAsset,
    pub locations: Vec<DuplicateLocation>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct DuplicatePage {
    pub images: Vec<DuplicateImage>,
    pub next: Option<AssetCursor>,
    /// Set on the first page only.
    pub summary: Option<DuplicateSummary>,
}

/// Physical files per image: each location, except that locations sharing a
/// file identity (hard links) count once.
const DUPLICATED: &str = "SELECT asset_id, COUNT(*) AS copies, \
     COUNT(*) - COUNT(file_identity) + COUNT(DISTINCT file_identity) AS files \
     FROM file_locations WHERE availability != 'missing' \
     GROUP BY asset_id HAVING COUNT(*) > 1";

fn summary(connection: &Connection) -> Result<DuplicateSummary, DbError> {
    let (images, extra_copies, extra_bytes): (i64, i64, i64) = connection.query_row(
        &format!(
            "SELECT COUNT(*), COALESCE(SUM(d.copies - 1), 0), \
             COALESCE(SUM((d.files - 1) * a.byte_length), 0) \
             FROM ({DUPLICATED}) d JOIN content_assets a ON a.id = d.asset_id"
        ),
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let count = |value: i64| {
        u64::try_from(value).map_err(|_| DbError::InvalidStoredValue("file_locations"))
    };
    Ok(DuplicateSummary {
        images: count(images)?,
        extra_copies: count(extra_copies)?,
        extra_bytes: count(extra_bytes)?,
    })
}

fn locations(connection: &Connection, asset: Uuid) -> Result<Vec<DuplicateLocation>, DbError> {
    let mut statement = connection.prepare_cached(
        "SELECT s.display_path, l.relative_display_path, l.availability, l.file_identity \
         FROM file_locations l JOIN library_sources s ON s.id = l.source_id \
         WHERE l.asset_id = ?1 AND l.availability != 'missing' \
         ORDER BY s.display_path, l.relative_display_path",
    )?;
    let rows: Vec<(String, String, String, Option<Vec<u8>>)> = statement
        .query_map([asset.to_string()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    rows.iter()
        .map(|(source, relative, availability, identity)| {
            let hard_link = identity.as_ref().is_some_and(|identity| {
                rows.iter()
                    .filter(|other| other.3.as_ref() == Some(identity))
                    .count()
                    > 1
            });
            Ok(DuplicateLocation {
                source_display_path: source.clone(),
                relative_display_path: relative.clone(),
                availability: match availability.as_str() {
                    "online" => LocationAvailability::Online,
                    "offline" => LocationAvailability::Offline,
                    _ => return Err(DbError::InvalidStoredValue("file_locations.availability")),
                },
                hard_link,
            })
        })
        .collect()
}

/// One page of duplicated images in discovery order, keyset-paginated like
/// the Library.
fn duplicate_page(
    connection: &Connection,
    after: Option<&AssetCursor>,
    limit: u32,
) -> Result<DuplicatePage, DbError> {
    let limit = limit.clamp(1, MAX_BROWSE_PAGE);
    let (discovered_at, asset_id) = after.map_or((String::new(), String::new()), |cursor| {
        (cursor.discovered_at.clone(), cursor.asset_id.to_string())
    });
    let ids: Vec<String> = connection
        .prepare_cached(&format!(
            "SELECT a.id FROM ({DUPLICATED}) d JOIN content_assets a ON a.id = d.asset_id \
             WHERE (a.discovered_at, a.id) > (:discovered_at, :asset_id) \
             ORDER BY a.discovered_at, a.id LIMIT :fetch"
        ))?
        .query_map(
            named_params! {
                ":discovered_at": discovered_at,
                ":asset_id": asset_id,
                ":fetch": i64::from(limit) + 1,
            },
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    let has_more = ids.len() > limit as usize;
    let ids = ids
        .iter()
        .take(limit as usize)
        .map(|id| Uuid::parse_str(id))
        .collect::<Result<Vec<_>, _>>()?;
    let images = library_assets(connection, &ids)?
        .into_iter()
        .map(|asset| {
            Ok(DuplicateImage {
                locations: locations(connection, asset.asset_id)?,
                asset,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;
    let next = if has_more {
        images.last().map(|image| image.asset.cursor())
    } else {
        None
    };
    Ok(DuplicatePage {
        images,
        next,
        summary: after.is_none().then(|| summary(connection)).transpose()?,
    })
}

impl PooledReader {
    pub fn duplicate_page(
        &self,
        after: Option<&AssetCursor>,
        limit: u32,
    ) -> Result<DuplicatePage, DbError> {
        duplicate_page(self, after, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use crate::test_support::{key, register};

    #[test]
    fn duplicates_list_every_retained_copy_and_skip_single_files() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let single = register(&mut db, source, "single.arw", 1, 0);
        let copied = register(&mut db, source, "2026/a.arw", 2, 0);
        assert_eq!(register(&mut db, source, "backup/a.arw", 2, 0), copied);
        assert_eq!(register(&mut db, source, "old/a.arw", 2, 0), copied);
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' \
                 WHERE relative_display_path = 'old/a.arw'",
                [],
            )
            .unwrap();

        let page = duplicate_page(&db.connection, None, 10).unwrap();
        assert_eq!(page.images.len(), 1);
        let image = &page.images[0];
        assert_eq!(image.asset.asset_id, copied);
        assert_ne!(image.asset.asset_id, single);
        let paths: Vec<&str> = image
            .locations
            .iter()
            .map(|location| location.relative_display_path.as_str())
            .collect();
        // A missing location is no longer a copy.
        assert_eq!(paths, ["2026/a.arw", "backup/a.arw"]);
        assert_eq!(image.locations[0].source_display_path, "/photos");
        assert!(!image.locations[0].hard_link);
        let summary = page.summary.unwrap();
        assert_eq!(summary.images, 1);
        assert_eq!(summary.extra_copies, 1);
        assert_eq!(summary.extra_bytes, image.asset.byte_length);
    }

    #[test]
    fn hard_links_are_marked_and_take_no_extra_space() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.arw", 3, 0);
        register(&mut db, source, "link.arw", 3, 0);
        register(&mut db, source, "copy.arw", 3, 0);
        db.connection
            .execute(
                "UPDATE file_locations SET file_identity = x'0102' \
                 WHERE relative_display_path IN ('a.arw', 'link.arw')",
                [],
            )
            .unwrap();
        let page = duplicate_page(&db.connection, None, 10).unwrap();
        let links: Vec<(&str, bool)> = page.images[0]
            .locations
            .iter()
            .map(|location| (location.relative_display_path.as_str(), location.hard_link))
            .collect();
        assert_eq!(
            links,
            [("a.arw", true), ("copy.arw", false), ("link.arw", true)]
        );
        let summary = page.summary.unwrap();
        assert_eq!(summary.extra_copies, 2);
        // Two physical files: the linked pair and the real copy.
        assert_eq!(summary.extra_bytes, page.images[0].asset.byte_length);
        assert_eq!(page.images[0].asset.asset_id, asset);
    }

    #[test]
    fn pages_follow_discovery_order_without_repeats() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let mut expected = Vec::new();
        for digest in 1..=5 {
            let asset = register(&mut db, source, &format!("{digest}.arw"), digest, 0);
            register(&mut db, source, &format!("copy/{digest}.arw"), digest, 0);
            expected.push(asset);
        }
        let first = duplicate_page(&db.connection, None, 2).unwrap();
        assert!(first.summary.is_some());
        let mut seen: Vec<Uuid> = first.images.iter().map(|i| i.asset.asset_id).collect();
        let mut next = first.next;
        while let Some(cursor) = next {
            let page = duplicate_page(&db.connection, Some(&cursor), 2).unwrap();
            assert!(page.summary.is_none());
            seen.extend(page.images.iter().map(|i| i.asset.asset_id));
            next = page.next;
        }
        let mut sorted = expected.clone();
        sorted.sort();
        let mut seen_sorted = seen.clone();
        seen_sorted.sort();
        assert_eq!(seen.len(), 5);
        assert_eq!(seen_sorted, sorted);
    }
}
