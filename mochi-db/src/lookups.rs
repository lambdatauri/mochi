//! Small read helpers for interface lookups: tag autocomplete and display
//! labels for job targets.

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::{DbError, PooledReader};

/// Most suggestions returned for one autocomplete request.
pub const MAX_KEYWORD_SUGGESTIONS: u32 = 20;

/// Visible keywords whose normalized form starts with `prefix`, most used
/// first. Blocked and hidden keywords are never suggested.
fn keywords_with_prefix(
    connection: &Connection,
    prefix: &str,
    limit: u32,
) -> Result<Vec<String>, DbError> {
    let pattern = format!(
        "{}%",
        prefix
            .trim()
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut statement = connection.prepare(
        "SELECT k.display FROM keywords k \
         LEFT JOIN asset_keywords ak ON ak.keyword_id = k.id \
         WHERE k.normalized LIKE ?1 ESCAPE '\\' \
         AND NOT EXISTS (SELECT 1 FROM vocabulary_rules vr \
             WHERE vr.source_keyword_id = k.id AND vr.kind IN ('hide', 'block')) \
         GROUP BY k.id ORDER BY COUNT(ak.asset_id) DESC, k.normalized LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![pattern, limit.min(MAX_KEYWORD_SUGGESTIONS)],
        |row| row.get(0),
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A short label for an asset (its first available file name) or a source
/// (its display path), for showing job targets.
fn asset_label(connection: &Connection, asset_id: Uuid) -> Result<Option<String>, DbError> {
    Ok(connection
        .query_row(
            "SELECT relative_display_path FROM file_locations WHERE asset_id = ?1 \
             ORDER BY availability = 'missing', relative_display_path LIMIT 1",
            [asset_id.to_string()],
            |row| row.get(0),
        )
        .optional()?)
}

/// The folder and relative path of one copy of an asset, preferring one that
/// is not missing: `(source folder, relative path)`.
fn asset_location(
    connection: &Connection,
    asset_id: Uuid,
) -> Result<Option<(String, String)>, DbError> {
    Ok(connection
        .query_row(
            "SELECT s.display_path, l.relative_display_path FROM file_locations l \
             JOIN library_sources s ON s.id = l.source_id WHERE l.asset_id = ?1 \
             ORDER BY l.availability = 'missing', l.relative_display_path LIMIT 1",
            [asset_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn source_label(connection: &Connection, source_id: Uuid) -> Result<Option<String>, DbError> {
    Ok(connection
        .query_row(
            "SELECT display_path FROM library_sources WHERE id = ?1",
            [source_id.to_string()],
            |row| row.get(0),
        )
        .optional()?)
}

impl PooledReader {
    pub fn keywords_with_prefix(&self, prefix: &str, limit: u32) -> Result<Vec<String>, DbError> {
        keywords_with_prefix(self, prefix, limit)
    }

    pub fn asset_label(&self, asset_id: Uuid) -> Result<Option<String>, DbError> {
        asset_label(self, asset_id)
    }

    pub fn source_label(&self, source_id: Uuid) -> Result<Option<String>, DbError> {
        source_label(self, source_id)
    }

    pub fn asset_location(&self, asset_id: Uuid) -> Result<Option<(String, String)>, DbError> {
        asset_location(self, asset_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    #[test]
    fn prefix_matches_are_literal_and_skip_hidden_keywords() {
        let db = Database::open_in_memory_for_tests();
        for (id, normalized) in [
            ("k1", "dog"),
            ("k2", "dogwood"),
            ("k3", "d_g"),
            ("k4", "dogma"),
        ] {
            db.connection
                .execute(
                    "INSERT INTO keywords (id, normalized, display) VALUES (?1, ?2, ?2)",
                    params![id, normalized],
                )
                .unwrap();
        }
        db.connection
            .execute(
                "INSERT INTO vocabulary_rules (id, kind, source_keyword_id) VALUES ('r', 'hide', 'k4')",
                [],
            )
            .unwrap();
        let found = keywords_with_prefix(&db.connection, " DOG", 10).unwrap();
        assert_eq!(found, ["dog", "dogwood"]);
        assert!(keywords_with_prefix(&db.connection, "d_", 10).unwrap() == ["d_g"]);
        assert!(
            keywords_with_prefix(&db.connection, "%", 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn asset_location_names_the_folder_and_file() {
        use crate::test_support::{key, register};
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "2026/a.cr3", 1, 0);
        assert_eq!(
            asset_location(&db.connection, asset).unwrap(),
            Some(("/photos".to_owned(), "2026/a.cr3".to_owned()))
        );
        assert_eq!(
            asset_location(&db.connection, Uuid::new_v4()).unwrap(),
            None
        );
    }
}
