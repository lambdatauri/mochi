//! The folders kept from when Mochi was called Loupe (ADR 0021).
//!
//! An existing Loupe library keeps working from its folders. When the user
//! asks to rename them, Mochi records the request and restarts; the next
//! launch renames the folders before anything opens them, then repoints
//! model files that lived in the data folder.

use std::path::PathBuf;
use std::time::Duration;

use mochi_core::PlatformPaths;
use mochi_db::Database;
use mochi_platform::NativePlatformPaths;
use tauri::{AppHandle, State};

use crate::ipc::LegacyFoldersDto;
use crate::shell::{AppState, CommandResult};
use crate::storage::{canonical, moved_profiles_from};

/// Present in the older data folder while a rename waits for the restart.
const REQUEST: &str = ".rename-folders-requested";
/// The previous process may still hold its files briefly after a restart.
const RENAME_ATTEMPTS: u32 = 40;
const RENAME_RETRY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyStatus {
    /// The current folders are in use.
    Current,
    /// The Loupe folders are in use and can be renamed.
    InUse,
    /// A requested rename failed; the Loupe folders are still in use.
    RenameFailed,
}

/// What startup did about the Loupe folders.
pub struct Startup {
    pub paths: NativePlatformPaths,
    pub status: LegacyStatus,
    /// Spellings of the renamed data folder and where it is now.
    renamed_data: Option<(Vec<PathBuf>, PathBuf)>,
    error: Option<std::io::Error>,
}

/// Rename the Loupe folders if the user asked to. Runs before logging and
/// the database open any file inside them.
#[must_use]
pub fn prepare(paths: NativePlatformPaths) -> Startup {
    let unchanged = |paths, status| Startup {
        paths,
        status,
        renamed_data: None,
        error: None,
    };
    if paths.newer().is_none() {
        return unchanged(paths, LegacyStatus::Current);
    }
    let request = paths.data_dir().join(REQUEST);
    if !request.exists() {
        return unchanged(paths, LegacyStatus::InUse);
    }
    let old_data = paths.data_dir().to_path_buf();
    let spellings = vec![canonical(&old_data), old_data];
    let mut attempt = 0;
    loop {
        match paths.rename_to_newer() {
            Ok(renamed) => {
                let _ = std::fs::remove_file(renamed.data_dir().join(REQUEST));
                let data = renamed.data_dir().to_path_buf();
                return Startup {
                    paths: renamed,
                    status: LegacyStatus::Current,
                    renamed_data: Some((spellings, data)),
                    error: None,
                };
            }
            Err(_) if attempt + 1 < RENAME_ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(RENAME_RETRY);
            }
            Err(error) => {
                let _ = std::fs::remove_file(&request);
                return Startup {
                    error: Some(error),
                    ..unchanged(paths, LegacyStatus::RenameFailed)
                };
            }
        }
    }
}

impl Startup {
    /// Log the outcome and repoint model files that moved with the data
    /// folder. A failed repoint leaves those profiles for the user to set up
    /// again; the library itself is unaffected.
    pub fn finish(&self, database: &mut Database) {
        if let Some(error) = &self.error {
            tracing::warn!(%error, "could not rename the Loupe folders; still using them");
        }
        let Some((spellings, data)) = &self.renamed_data else {
            return;
        };
        tracing::info!("renamed the Loupe folders to Mochi");
        let moved = database
            .model_profiles()
            .map(|profiles| moved_profiles_from(&profiles, spellings, data));
        match moved.and_then(|moved| database.repoint_model_profiles(&moved)) {
            Ok(()) => {}
            Err(error) => tracing::warn!(%error, "could not repoint models in the renamed folder"),
        }
    }
}

#[tauri::command]
pub fn get_legacy_folders(state: State<'_, AppState>) -> LegacyFoldersDto {
    LegacyFoldersDto {
        in_use: state.legacy_folders != LegacyStatus::Current,
        rename_failed: state.legacy_folders == LegacyStatus::RenameFailed,
    }
}

/// Ask the next launch to rename the Loupe folders, then restart.
#[tauri::command]
pub async fn rename_legacy_folders(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    if state.legacy_folders == LegacyStatus::Current {
        return Err("Mochi already uses its own folders.".to_owned());
    }
    if state.storage_control.running() {
        return Err("Wait for the folder move to finish.".to_owned());
    }
    std::fs::write(state.storage.data_dir.join(REQUEST), b"")
        .map_err(|_| "The rename could not be scheduled.".to_owned())?;
    tracing::info!("renaming the Loupe folders; restarting");
    app.request_restart();
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn current_folders_need_nothing() {
        let root = tempfile::tempdir().unwrap();
        let paths = NativePlatformPaths::for_tests(root.path(), "mochi", None);
        let startup = prepare(paths.clone());
        assert_eq!(startup.status, LegacyStatus::Current);
        assert_eq!(startup.paths, paths);
    }

    #[test]
    fn loupe_folders_are_renamed_only_on_request() {
        let root = tempfile::tempdir().unwrap();
        let mochi = NativePlatformPaths::for_tests(root.path(), "mochi", None);
        let loupe = NativePlatformPaths::for_tests(root.path(), "loupe", Some(mochi.clone()));
        std::fs::create_dir_all(loupe.data_dir().join("models")).unwrap();
        std::fs::write(loupe.data_dir().join("models/m.gguf"), b"m").unwrap();

        let startup = prepare(loupe.clone());
        assert_eq!(startup.status, LegacyStatus::InUse);
        assert_eq!(startup.paths, loupe);

        std::fs::write(loupe.data_dir().join(REQUEST), b"").unwrap();
        let startup = prepare(loupe.clone());
        assert_eq!(startup.status, LegacyStatus::Current);
        assert_eq!(startup.paths, mochi);
        assert!(mochi.data_dir().join("models/m.gguf").is_file());
        assert!(!mochi.data_dir().join(REQUEST).exists());

        let mut database = Database::open(&root.path().join("library.sqlite")).unwrap();
        let old_model = loupe.data_dir().join("models/m.gguf");
        database
            .record_model_profile(&mochi_db::ModelProfileRecord {
                id: "bonsai".into(),
                kind: "bonsai".into(),
                model_identity: "m".into(),
                model_path_key: mochi_platform::path_key(&old_model).as_bytes().to_vec(),
                projector_path_key: mochi_platform::path_key(std::path::Path::new(
                    "/elsewhere/p.gguf",
                ))
                .as_bytes()
                .to_vec(),
                verified_at: String::new(),
            })
            .unwrap();
        startup.finish(&mut database);
        assert_eq!(
            database.model_profiles().unwrap()[0].model_path_key,
            mochi_platform::path_key(&mochi.data_dir().join("models/m.gguf"))
                .as_bytes()
                .to_vec()
        );
    }
}
