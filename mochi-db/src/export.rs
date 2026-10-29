//! A user-requested copy of the whole library database.

use std::path::Path;

use crate::{Database, DbError};

impl Database {
    /// Write a consistent, compacted copy of the database to `destination`,
    /// which must not exist yet. The copy holds every indexed record, edit,
    /// group, and setting, including folder paths and file names.
    pub fn export_snapshot(&self, destination: &Path) -> Result<(), DbError> {
        let destination = destination.to_str().ok_or(DbError::NonUtf8ExportPath)?;
        self.connection.execute("VACUUM INTO ?1", [destination])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::test_support::{key, register};
    use crate::{Database, DbError, SourceAddition};

    #[test]
    fn exported_copy_opens_with_the_indexed_records() {
        let directory = tempfile::tempdir().unwrap();
        let mut database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let SourceAddition::Added(source) = database
            .add_source_unless_overlapping(&key("/photos"), "/photos", &|_, _| false)
            .unwrap()
        else {
            panic!("source not added");
        };
        register(&mut database, source, "a.cr3", 1, 0);
        let destination = directory.path().join("export.sqlite");

        database.export_snapshot(&destination).unwrap();

        let copy = Connection::open(&destination).unwrap();
        let sources: i64 = copy
            .query_row(
                "SELECT COUNT(*) FROM library_sources WHERE id = ?1",
                [source.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let locations: i64 = copy
            .query_row("SELECT COUNT(*) FROM file_locations", [], |row| row.get(0))
            .unwrap();
        assert_eq!((sources, locations), (1, 1));
    }

    #[test]
    fn export_never_overwrites_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let destination = directory.path().join("taken.sqlite");
        std::fs::write(&destination, b"keep me").unwrap();

        assert!(matches!(
            database.export_snapshot(&destination),
            Err(DbError::Sql(_))
        ));
        assert_eq!(std::fs::read(&destination).unwrap(), b"keep me");
    }
}
