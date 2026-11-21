//! Replacing the library with one exported on another computer (ADR 0036).
//!
//! **Import library…** checks the chosen file and stages a copy in the data
//! folder; nothing changes until Mochi restarts. At the next start, before the
//! database is opened, the current library is backed up to `backups/` and the
//! staged copy takes its place. Once it is open and migrated, its paths are
//! re-encoded for this system when it came from another one, and previews
//! missing from this computer's cache are forgotten, so a rescan of each
//! folder regenerates them. If the imported library cannot be opened, the
//! backup is put back.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mochi_db::{Database, LibraryFileError, inspect_library_file};
use mochi_platform::key_for_this_platform;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::ipc::{LibraryImportStagedDto, LibraryImportedDto};
use crate::shell::{AppState, CommandResult};

/// The staged library, waiting for the next start.
const PENDING_FILE: &str = "library-import.sqlite";
const STAGING_FILE: &str = ".library-import.tmp";
const LIBRARY_FILE: &str = "library.sqlite";
const BACKUP_FOLDER: &str = "backups";

/// The outcome of an import applied at this start, until the interface asks.
#[derive(Clone, Default)]
pub struct ImportStatus(Arc<Mutex<Option<LibraryImportedDto>>>);

impl ImportStatus {
    fn set(&self, imported: LibraryImportedDto) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(imported);
    }

    pub fn set_failed(&self) {
        self.set(LibraryImportedDto::failed());
    }

    pub fn has_failed(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|imported| imported.failed)
    }

    fn take(&self) -> Option<LibraryImportedDto> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

/// A staged library swapped in at this start.
pub struct Swapped {
    backup: Option<PathBuf>,
}

fn library_files(data_dir: &Path) -> [PathBuf; 3] {
    [
        data_dir.join(LIBRARY_FILE),
        data_dir.join(format!("{LIBRARY_FILE}-wal")),
        data_dir.join(format!("{LIBRARY_FILE}-shm")),
    ]
}

fn remove_library(data_dir: &Path) -> io::Result<()> {
    for file in library_files(data_dir) {
        match fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Swap a staged library in, before the database is opened. The current
/// library is backed up first; without a verified backup nothing is swapped
/// and the staged file is dropped.
pub fn swap_in_pending(data_dir: &Path, status: &ImportStatus) -> Option<Swapped> {
    let pending = data_dir.join(PENDING_FILE);
    if !pending.is_file() {
        return None;
    }
    let current = data_dir.join(LIBRARY_FILE);
    let backup = if current.is_file() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let folder = data_dir.join(BACKUP_FOLDER);
        let backup = folder.join(format!("library-before-import-{stamp}.sqlite"));
        // A snapshot through SQLite includes what is still in the WAL.
        let saved = fs::create_dir_all(&folder).is_ok()
            && Database::open(&current)
                .and_then(|database| database.export_snapshot(&backup))
                .is_ok()
            && inspect_library_file(&backup).is_ok();
        if !saved {
            tracing::warn!("the library could not be backed up; the import was not applied");
            let _ = fs::remove_file(&pending);
            status.set(LibraryImportedDto::failed());
            return None;
        }
        Some(backup)
    } else {
        None
    };
    if let Err(error) =
        remove_library(data_dir).and_then(|()| fs::rename(&pending, data_dir.join(LIBRARY_FILE)))
    {
        tracing::warn!(kind = ?error.kind(), "the imported library could not be put in place");
        restore(data_dir, backup.as_deref());
        let _ = fs::remove_file(&pending);
        status.set(LibraryImportedDto::failed());
        return None;
    }
    tracing::info!("imported library put in place");
    Some(Swapped { backup })
}

/// Put the backed-up library back after the imported one failed to open.
pub fn restore(data_dir: &Path, backup: Option<&Path>) {
    let Some(backup) = backup else {
        return;
    };
    if remove_library(data_dir)
        .and_then(|()| fs::copy(backup, data_dir.join(LIBRARY_FILE)).map(|_| ()))
        .is_err()
    {
        tracing::error!("the previous library could not be restored from its backup");
    }
}

impl Swapped {
    /// The backup to restore if the imported library does not open.
    pub fn backup(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    /// Adapt the opened, migrated library to this computer.
    pub fn finish(self, database: &mut Database, cache_dir: &Path, status: &ImportStatus) {
        let adoption = match database.adopt_imported_library(&key_for_this_platform) {
            Ok(adoption) => adoption,
            Err(error) => {
                tracing::warn!(%error, "the imported library could not be adapted");
                mochi_db::ImportAdoption::default()
            }
        };
        let forgotten = database
            .forget_missing_previews(&|relative| cache_dir.join(relative).is_file())
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "missing previews could not be checked");
                0
            });
        tracing::info!(
            folders = adoption.folders,
            other_system = adoption.other_system,
            converted = adoption.converted_paths,
            unconvertible = adoption.unconvertible_paths,
            forgotten_previews = forgotten,
            "imported library adapted"
        );
        status.set(LibraryImportedDto {
            failed: false,
            folders: adoption.folders,
            other_system: adoption.other_system,
            unconvertible_paths: adoption.unconvertible_paths,
            missing_previews: forgotten,
        });
    }
}

/// What the import applied at this start did, once.
#[tauri::command]
pub fn take_library_import(state: State<'_, AppState>) -> Option<LibraryImportedDto> {
    state.library_import.take()
}

fn file_error_message(error: &LibraryFileError) -> String {
    match error {
        LibraryFileError::NotALibrary => "That file is not a Mochi library export.".to_owned(),
        LibraryFileError::Damaged => "That library file is damaged.".to_owned(),
        LibraryFileError::Newer(_) => {
            "That library was exported by a newer Mochi. Update Mochi first.".to_owned()
        }
        LibraryFileError::Sql(_) => "That file cannot be read as a Mochi library.".to_owned(),
    }
}

/// Ask for an exported library, check it, and stage it to replace this
/// library at the next start. Returns `None` when the user cancels.
#[tauri::command]
pub async fn import_library(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Option<LibraryImportStagedDto>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Import a Mochi library")
        .add_filter("SQLite database", &["sqlite", "db"])
        .pick_file(move |file| {
            let _ = sender.send(file);
        });
    let Some(file) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let source = file
        .into_path()
        .map_err(|_| "the chosen file is not a local path".to_owned())?;
    let data_dir = state.storage.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || stage(&source, &data_dir))
        .await
        .map_err(|_| "the request was interrupted".to_owned())?
        .map(Some)
}

/// Check `source` and copy it into the data folder under the staged name.
fn stage(source: &Path, data_dir: &Path) -> CommandResult<LibraryImportStagedDto> {
    if source.starts_with(data_dir) {
        return Err("Choose an exported library outside Mochi's data folder.".to_owned());
    }
    let summary = inspect_library_file(source).map_err(|error| file_error_message(&error))?;
    let staging = data_dir.join(STAGING_FILE);
    let copied = fs::copy(source, &staging)
        .and_then(|_| fs::File::open(&staging)?.sync_all())
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "the library could not be staged");
            "The library could not be copied into Mochi's data folder.".to_owned()
        });
    if let Err(message) = copied {
        let _ = fs::remove_file(&staging);
        return Err(message);
    }
    // The copy is checked again, so a file that changed while it was read
    // is never swapped in.
    if let Err(error) = inspect_library_file(&staging) {
        let _ = fs::remove_file(&staging);
        return Err(file_error_message(&error));
    }
    fs::rename(&staging, data_dir.join(PENDING_FILE)).map_err(|_| {
        let _ = fs::remove_file(&staging);
        "The library could not be copied into Mochi's data folder.".to_owned()
    })?;
    tracing::info!(
        images = summary.images,
        folders = summary.folders,
        "library staged for import"
    );
    Ok(LibraryImportStagedDto {
        images: summary.images,
        folders: summary.folders,
    })
}

/// Drop a staged library before it is applied.
#[tauri::command]
pub async fn cancel_library_import(state: State<'_, AppState>) -> CommandResult<()> {
    let pending = state.storage.data_dir.join(PENDING_FILE);
    match tokio::fs::remove_file(pending).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err("The staged library could not be removed.".to_owned())
        }
        _ => Ok(()),
    }
}

/// Restart Mochi so a staged library replaces the current one.
#[tauri::command]
pub fn restart_for_library_import(app: AppHandle) {
    tracing::info!("restarting to import a library");
    app.restart();
}

#[cfg(test)]
mod tests {
    use mochi_db::Database;

    use super::*;

    fn library(path: &Path, folder: &str) {
        let mut database = Database::open(path).unwrap();
        database
            .add_source(&mochi_platform::path_key(Path::new(folder)), folder)
            .unwrap();
    }

    fn folders(path: &Path) -> Vec<String> {
        drop(Database::open(path).unwrap());
        let reads = mochi_db::ReadPool::open(path, mochi_db::ReadPoolOptions::default()).unwrap();
        let reader = reads.get().unwrap();
        reader
            .sources()
            .unwrap()
            .into_iter()
            .map(|source| source.display_path)
            .collect()
    }

    #[test]
    fn a_staged_library_replaces_the_current_one_after_a_backup() {
        let data = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        library(&data.path().join(LIBRARY_FILE), "/current");
        let export = elsewhere.path().join("export.sqlite");
        library(&export, "/imported");

        let staged = stage(&export, data.path()).unwrap();
        assert_eq!((staged.images, staged.folders), (0, 1));
        assert!(data.path().join(PENDING_FILE).is_file());

        let status = ImportStatus::default();
        let swapped = swap_in_pending(data.path(), &status).unwrap();
        assert!(!data.path().join(PENDING_FILE).exists());
        assert_eq!(folders(&data.path().join(LIBRARY_FILE)), ["/imported"]);
        let backup = swapped.backup().unwrap().to_path_buf();
        assert_eq!(folders(&backup), ["/current"]);

        let mut database = Database::open(&data.path().join(LIBRARY_FILE)).unwrap();
        swapped.finish(&mut database, data.path(), &status);
        let imported = status.take().unwrap();
        assert!(!imported.failed);
        assert!(!imported.other_system);
        assert!(status.take().is_none());

        // Nothing staged: nothing happens.
        assert!(swap_in_pending(data.path(), &status).is_none());
    }

    #[test]
    fn only_mochi_libraries_are_staged() {
        let data = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let text = elsewhere.path().join("notes.sqlite");
        fs::write(&text, b"just some text, not a database").unwrap();
        assert!(stage(&text, data.path()).is_err());
        assert!(!data.path().join(PENDING_FILE).exists());
        assert!(!data.path().join(STAGING_FILE).exists());
    }

    #[test]
    fn the_backup_is_restored_when_asked() {
        let data = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        library(&data.path().join(LIBRARY_FILE), "/current");
        let export = elsewhere.path().join("export.sqlite");
        library(&export, "/imported");
        stage(&export, data.path()).unwrap();
        let swapped = swap_in_pending(data.path(), &ImportStatus::default()).unwrap();
        restore(data.path(), swapped.backup());
        assert_eq!(folders(&data.path().join(LIBRARY_FILE)), ["/current"]);
    }
}
