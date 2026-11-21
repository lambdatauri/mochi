//! Replacing the library with one exported on another computer (ADR 0036).
//!
//! The exported file is checked before it is staged, and adapted once it has
//! been opened and migrated in place of the previous library. Every path key
//! names the platform that wrote it, so a library from another system has its
//! folder roots and relative paths re-encoded for this one. File IDs from the
//! other computer are dropped, since they cannot match here. Folders keep
//! their records and are re-attached with Locate, after which a quick rescan
//! finds unchanged files by path, size, and modification time.

use std::path::Path;

use mochi_core::{JobKind, PathKey};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::{Database, DbError, SCHEMA_VERSION};

/// What an exported library holds, read before it replaces this one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibraryFileSummary {
    pub schema_version: i64,
    pub images: u64,
    pub folders: u64,
}

/// Why a file cannot be imported as a Mochi library.
#[derive(Debug, thiserror::Error)]
pub enum LibraryFileError {
    #[error("the file is not a Mochi library")]
    NotALibrary,
    #[error("the library file is damaged")]
    Damaged,
    #[error("the library was written by a newer Mochi (schema {0})")]
    Newer(i64),
    #[error("SQLite error: {0}")]
    Sql(#[from] rusqlite::Error),
}

/// Check that `path` is an intact Mochi library this version can open,
/// without changing it.
pub fn inspect_library_file(path: &Path) -> Result<LibraryFileSummary, LibraryFileError> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Any non-database file fails here or on the first query.
    let check: String = connection
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|_| LibraryFileError::NotALibrary)?;
    if check != "ok" {
        return Err(LibraryFileError::Damaged);
    }
    let has = |table: &str| -> Result<bool, rusqlite::Error> {
        connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |_| Ok(()),
            )
            .optional()
            .map(|found| found.is_some())
    };
    if !(has("schema_migrations")? && has("library_sources")? && has("content_assets")?) {
        return Err(LibraryFileError::NotALibrary);
    }
    let schema_version: i64 = connection.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    if schema_version < 1 {
        return Err(LibraryFileError::NotALibrary);
    }
    if schema_version > SCHEMA_VERSION {
        return Err(LibraryFileError::Newer(schema_version));
    }
    let count = |table: &str| -> Result<u64, rusqlite::Error> {
        connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count.max(0) as u64)
    };
    Ok(LibraryFileSummary {
        schema_version,
        images: count("content_assets")?,
        folders: count("library_sources")?,
    })
}

/// Re-encodes a path key written on another platform for this one. `lossy`
/// replaces what this platform cannot name instead of refusing; it returns
/// the key unchanged when it already belongs here.
pub type KeyConverter<'a> = &'a dyn Fn(&PathKey, bool) -> Option<PathKey>;

/// What adapting an imported library changed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImportAdoption {
    /// The library was written on another kind of system.
    pub other_system: bool,
    pub folders: u64,
    /// File paths re-encoded for this system.
    pub converted_paths: u64,
    /// File paths this system cannot name; those copies turn up missing.
    pub unconvertible_paths: u64,
}

impl Database {
    /// Adapt a library just imported from another computer. Scan, hashing,
    /// and preview jobs from the other computer are dropped; registering the
    /// files again on a rescan queues previews that are missing. On a library
    /// from another kind of system, every stored path is re-encoded, file IDs
    /// and folder and Lightroom settings are cleared, and model and runtime
    /// records, whose files are not on this computer, are removed.
    pub fn adopt_imported_library(
        &mut self,
        convert: KeyConverter<'_>,
    ) -> Result<ImportAdoption, DbError> {
        let transaction = self.connection.transaction()?;
        let mut adoption = ImportAdoption::default();
        let sources: Vec<(String, Vec<u8>, Option<Vec<u8>>)> = transaction
            .prepare("SELECT id, path_key, volume_relative_key FROM library_sources")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        adoption.folders = sources.len() as u64;
        for (id, root, volume_relative) in &sources {
            let root = PathKey::from_bytes(root.clone());
            // A folder root only has to be located again, so it is kept
            // readable even where this system cannot name it exactly.
            let Some(converted) = convert(&root, true) else {
                continue;
            };
            if converted == root {
                continue;
            }
            adoption.other_system = true;
            let volume_relative = volume_relative
                .as_ref()
                .and_then(|key| convert(&PathKey::from_bytes(key.clone()), false));
            transaction.execute(
                "UPDATE OR IGNORE library_sources SET path_key = ?2, volume_relative_key = ?3 \
                 WHERE id = ?1",
                params![
                    id,
                    converted.as_bytes(),
                    volume_relative.as_ref().map(PathKey::as_bytes)
                ],
            )?;
        }
        if adoption.other_system {
            let locations: Vec<(i64, Vec<u8>)> = transaction
                .prepare("SELECT rowid, relative_path_key FROM file_locations")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let mut update = transaction.prepare(
                "UPDATE OR IGNORE file_locations SET relative_path_key = ?2 WHERE rowid = ?1",
            )?;
            for (rowid, relative) in locations {
                let relative = PathKey::from_bytes(relative);
                match convert(&relative, false) {
                    Some(converted) if converted != relative => {
                        update.execute(params![rowid, converted.as_bytes()])?;
                        adoption.converted_paths += 1;
                    }
                    Some(_) => {}
                    None => adoption.unconvertible_paths += 1,
                }
            }
            drop(update);
            transaction.execute_batch(
                "UPDATE file_locations SET file_identity = NULL; \
                 DELETE FROM location_hash_cache; \
                 DELETE FROM settings WHERE key IN ('cache_dir', 'models_dir', 'lightroom_wine'); \
                 DELETE FROM model_profiles; \
                 DELETE FROM installed_runtimes;",
            )?;
        }
        transaction.execute(
            "DELETE FROM jobs WHERE state IN ('queued', 'leased') AND kind IN (?1, ?2, ?3, ?4)",
            params![
                JobKind::SourceReconciliation.as_str(),
                JobKind::FullFileHashing.as_str(),
                JobKind::PreviewGeneration.as_str(),
                JobKind::PreviewConversion.as_str(),
            ],
        )?;
        transaction.commit()?;
        Ok(adoption)
    }

    /// Forget ready previews whose cached files `present` cannot find, as
    /// after an import without the preview cache. Their images get new
    /// previews when a rescan registers their files. Returns how many.
    pub fn forget_missing_previews(
        &mut self,
        present: &dyn Fn(&str) -> bool,
    ) -> Result<u64, DbError> {
        let transaction = self.connection.transaction()?;
        let ready: Vec<(String, String, String, String)> = transaction
            .prepare(
                "SELECT asset_id, generator_version, preview_path, thumbnail_path \
                 FROM previews WHERE status = 'ready'",
            )?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut forgotten = 0;
        for (asset, version, preview, thumbnail) in ready {
            if !(present(&preview) && present(&thumbnail)) {
                transaction.execute(
                    "DELETE FROM previews WHERE asset_id = ?1 AND generator_version = ?2",
                    params![asset, version],
                )?;
                forgotten += 1;
            }
        }
        transaction.commit()?;
        Ok(forgotten)
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::PathKey;

    use super::{LibraryFileError, inspect_library_file};
    use crate::Database;
    use crate::test_support::{key, register};

    /// Turns `/` into `\` behind a different tag, as moving a library from
    /// a Unix system to Windows does; refuses names with `?`.
    fn to_other_system(key: &PathKey, lossy: bool) -> Option<PathKey> {
        let bytes = key.as_bytes();
        if bytes.first() == Some(&9) {
            return Some(key.clone());
        }
        // Test keys carry no platform tag; all of their bytes are the path.
        let text = String::from_utf8_lossy(bytes).replace('/', "\\");
        if text.contains('?') {
            return lossy.then(|| PathKey::from_bytes([&[9u8][..], text.as_bytes()].concat()));
        }
        Some(PathKey::from_bytes([&[9u8][..], text.as_bytes()].concat()))
    }

    #[test]
    fn libraries_are_checked_before_import() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("export.sqlite");
        {
            let mut db = Database::open_in_memory_for_tests();
            let source = db.add_source(&key("/photos"), "/photos").unwrap();
            register(&mut db, source, "a.cr3", 1, 0);
            db.export_snapshot(&path).unwrap();
        }
        let summary = inspect_library_file(&path).unwrap();
        assert_eq!((summary.images, summary.folders), (1, 1));
        assert_eq!(summary.schema_version, crate::SCHEMA_VERSION);

        let text = directory.path().join("notes.sqlite");
        std::fs::write(&text, b"not a database at all, just some text").unwrap();
        assert!(matches!(
            inspect_library_file(&text),
            Err(LibraryFileError::NotALibrary)
        ));
        let other = directory.path().join("other.sqlite");
        rusqlite::Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE t (x INTEGER);")
            .unwrap();
        assert!(matches!(
            inspect_library_file(&other),
            Err(LibraryFileError::NotALibrary)
        ));

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("INSERT INTO schema_migrations(version) VALUES (9999)", [])
            .unwrap();
        assert!(matches!(
            inspect_library_file(&path),
            Err(LibraryFileError::Newer(9999))
        ));
    }

    #[test]
    fn libraries_from_another_system_have_their_paths_reencoded() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "2024/a.cr3", 1, 0);
        register(&mut db, source, "odd?.cr3", 2, 0);
        db.connection
            .execute_batch(
                "UPDATE file_locations SET file_identity = x'01'; \
                 INSERT INTO settings(key, value) VALUES ('cache_dir', 'x'), ('theme', 'dark');",
            )
            .unwrap();
        db.enqueue_source_scan(source, 0).unwrap();

        let adoption = db.adopt_imported_library(&to_other_system).unwrap();
        assert!(adoption.other_system);
        assert_eq!(
            (
                adoption.folders,
                adoption.converted_paths,
                adoption.unconvertible_paths
            ),
            (1, 1, 1)
        );
        let root: Vec<u8> = db
            .connection
            .query_row("SELECT path_key FROM library_sources", [], |r| r.get(0))
            .unwrap();
        assert_eq!(root, b"\x09\\photos");
        let relative: Vec<u8> = db
            .connection
            .query_row(
                "SELECT relative_path_key FROM file_locations WHERE asset_id = ?1",
                [asset.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(relative, b"\x092024\\a.cr3");
        let (identities, settings, jobs): (i64, i64, i64) = db
            .connection
            .query_row(
                "SELECT (SELECT COUNT(file_identity) FROM file_locations), \
                 (SELECT COUNT(*) FROM settings WHERE key = 'cache_dir'), \
                 (SELECT COUNT(*) FROM jobs WHERE state = 'queued')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((identities, settings, jobs), (0, 0, 0));
        // Other settings stay.
        assert!(db.settings().is_ok());

        // Adopting again changes nothing more.
        let again = db.adopt_imported_library(&to_other_system).unwrap();
        assert!(!again.other_system);
    }

    #[test]
    fn libraries_from_the_same_system_keep_their_paths_and_identities() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        register(&mut db, source, "a.cr3", 1, 0);
        db.connection
            .execute("UPDATE file_locations SET file_identity = x'01'", [])
            .unwrap();
        let same = |key: &PathKey, _lossy: bool| Some(key.clone());
        let adoption = db.adopt_imported_library(&same).unwrap();
        assert!(!adoption.other_system);
        assert_eq!(adoption.converted_paths, 0);
        let identities: i64 = db
            .connection
            .query_row("SELECT COUNT(file_identity) FROM file_locations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(identities, 1);
    }
}
