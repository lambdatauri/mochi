use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Database, DbError};

pub(crate) fn literal_query(query: &str) -> String {
    query
        .split_whitespace()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct SearchDocument<'a> {
    pub description: &'a str,
    pub tags: &'a str,
    pub categories: &'a str,
    pub filename: &'a str,
    pub folder: &'a str,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub document_id: i64,
    pub asset_id: Uuid,
}

/// Upsert the search row for `asset_id`; FTS follows through triggers.
pub(crate) fn write_search_document(
    connection: &rusqlite::Connection,
    asset_id: &str,
    document: &SearchDocument<'_>,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO search_documents(asset_id, description, tags, categories, filename, folder) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(asset_id) DO UPDATE SET \
         description = excluded.description, tags = excluded.tags, \
         categories = excluded.categories, filename = excluded.filename, \
         folder = excluded.folder",
        params![
            asset_id,
            document.description,
            document.tags,
            document.categories,
            document.filename,
            document.folder
        ],
    )?;
    Ok(())
}

impl Database {
    pub fn upsert_search_document(
        &mut self,
        asset_id: Uuid,
        document: &SearchDocument<'_>,
    ) -> Result<(), DbError> {
        write_search_document(&self.connection, &asset_id.to_string(), document)
    }

    pub fn delete_search_document(&mut self, asset_id: Uuid) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "DELETE FROM search_documents WHERE asset_id = ?1",
            [asset_id.to_string()],
        )? == 1)
    }

    /// Stable keyset order by document ID. Search ranking may be added separately.
    pub fn search_assets(
        &self,
        query: &str,
        after_document_id: Option<i64>,
        limit: u32,
    ) -> Result<Vec<SearchHit>, DbError> {
        if limit == 0 || query.trim().is_empty() {
            return Ok(Vec::new());
        }
        // User text is a literal search, not FTS5 query syntax. Quote each
        // whitespace-delimited term so punctuation and column names cannot
        // change the query or produce a syntax error.
        let literal_query = literal_query(query);
        let mut statement = self.connection.prepare(
            "SELECT d.id, d.asset_id FROM search_fts f \
             JOIN search_documents d ON d.id = f.rowid \
             WHERE search_fts MATCH ?1 AND d.id > ?2 \
             AND EXISTS (SELECT 1 FROM file_locations l \
              WHERE l.asset_id = d.asset_id AND l.availability != 'missing') \
             ORDER BY d.id LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![
                literal_query,
                after_document_id.unwrap_or(0),
                i64::from(limit)
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?;
        rows.map(|row| {
            let (document_id, id) = row?;
            Ok(SearchHit {
                document_id,
                asset_id: Uuid::parse_str(&id)?,
            })
        })
        .collect()
    }

    pub fn search_document_id(&self, asset_id: Uuid) -> Result<Option<i64>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM search_documents WHERE asset_id = ?1",
                [asset_id.to_string()],
                |row| row.get(0),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::{key, register};

    use super::{Database, SearchDocument};
    use crate::LibraryFilter;
    use crate::filter::filtered_asset_page;

    fn document<'a>(description: &'a str, tags: &'a str) -> SearchDocument<'a> {
        SearchDocument {
            description,
            tags,
            categories: "nature",
            filename: "photo.raw",
            folder: "library",
        }
    }

    #[test]
    fn fts_tracks_insert_update_delete_and_keyset_pages() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.raw", 1, 0);
        let second = register(&mut db, source, "b.raw", 2, 0);
        db.upsert_search_document(first, &document("oak forest", "trees"))
            .unwrap();
        db.upsert_search_document(second, &document("pine forest", "trees"))
            .unwrap();
        let page = db.search_assets("forest", None, 1).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(
            db.search_assets("forest", Some(page[0].document_id), 1)
                .unwrap()
                .len(),
            1
        );

        db.upsert_search_document(first, &document("desert dunes", "sand"))
            .unwrap();
        assert_eq!(db.search_assets("oak", None, 10).unwrap().len(), 0);
        assert_eq!(db.search_assets("desert", None, 10).unwrap().len(), 1);
        assert!(db.delete_search_document(second).unwrap());
        assert_eq!(db.search_assets("pine", None, 10).unwrap().len(), 0);

        register(&mut db, source, "a.raw", 3, 0);
        assert!(db.search_document_id(first).unwrap().is_some());
        assert_eq!(db.search_assets("desert", None, 10).unwrap().len(), 0);
    }

    #[test]
    fn search_hides_assets_whose_only_locations_are_missing() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.raw", 1, 0);
        db.upsert_search_document(asset, &document("oak forest", "trees"))
            .unwrap();
        assert_eq!(db.search_assets("oak", None, 10).unwrap().len(), 1);

        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' WHERE asset_id = ?1",
                [asset.to_string()],
            )
            .unwrap();
        assert!(db.search_assets("oak", None, 10).unwrap().is_empty());
    }

    #[test]
    fn search_treats_user_text_as_literals_not_fts_syntax() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.raw", 1, 0);
        db.upsert_search_document(asset, &document("forest", "night sky"))
            .unwrap();

        assert!(db.search_assets("\"", None, 10).unwrap().is_empty());
        assert!(
            db.search_assets("folder:forest", None, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(db.search_assets("night sky", None, 10).unwrap().len(), 1);
        assert!(db.search_assets("   ", None, 10).unwrap().is_empty());
    }

    #[test]
    fn filtered_search_pages_and_reflects_location_state() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "oak/a.raw", 1, 0);
        let second = register(&mut db, source, "oak/b.raw", 2, 0);
        db.upsert_search_document(first, &document("forest", "trees"))
            .unwrap();
        db.upsert_search_document(second, &document("forest", "trees"))
            .unwrap();
        // Pages run newest capture first.
        for (id, taken_at) in [(first, 200), (second, 100)] {
            db.connection
                .execute(
                    "UPDATE content_assets SET taken_at = ?2 WHERE id = ?1",
                    rusqlite::params![id.to_string(), taken_at],
                )
                .unwrap();
        }
        let filter = LibraryFilter {
            query: Some("forest".to_owned()),
            ..LibraryFilter::default()
        };

        let first_page = filtered_asset_page(&db.connection, &filter, None, 1).unwrap();
        assert_eq!(first_page.assets[0].asset_id, first);
        assert_eq!(first_page.assets[0].display_path, "oak/a.raw");
        let second_page =
            filtered_asset_page(&db.connection, &filter, first_page.next.as_ref(), 1).unwrap();
        assert_eq!(second_page.assets[0].asset_id, second);
        assert!(second_page.next.is_none());

        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' WHERE asset_id = ?1",
                [first.to_string()],
            )
            .unwrap();
        let visible = filtered_asset_page(&db.connection, &filter, None, 10).unwrap();
        assert_eq!(visible.assets.len(), 1);
        assert_eq!(visible.assets[0].asset_id, second);
    }
}
