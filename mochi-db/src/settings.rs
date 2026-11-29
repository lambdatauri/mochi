use mochi_core::PathKey;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::{Database, DbError, PooledReader};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// The interface language; `System` follows the operating system.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    En,
    Es,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendPreference {
    #[default]
    Cpu,
    Cuda,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    pub language: Language,
    pub backend: BackendPreference,
    pub active_model_profile: Option<String>,
    pub analysis_paused: bool,
    /// Simultaneous hash streams chosen by the user; `None` sizes them for
    /// the computer.
    pub hash_streams: Option<u32>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SettingsPatch {
    pub theme: Option<Theme>,
    pub language: Option<Language>,
    pub backend: Option<BackendPreference>,
    pub active_model_profile: Option<Option<String>>,
    pub analysis_paused: Option<bool>,
    pub hash_streams: Option<Option<u32>>,
}

/// A folder the user may move out of its platform default (plan §5.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageKind {
    /// Previews, thumbnails, and installed runtimes.
    Cache,
    /// Models and archives Mochi downloads itself.
    Models,
}

impl StorageKind {
    const fn key(self) -> &'static str {
        match self {
            Self::Cache => "cache_dir",
            Self::Models => "models_dir",
        }
    }
}

/// A model profile's files after a models-folder move.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MovedModelProfile {
    pub id: String,
    pub model_path_key: Vec<u8>,
    pub projector_path_key: Vec<u8>,
}

fn encode_key(key: &PathKey) -> String {
    key.as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn decode_key(value: &str) -> Option<PathKey> {
    if value.is_empty() || value.len() % 2 != 0 {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(value.get(index..index + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()
        .map(PathKey::from_bytes)
}

/// The chosen folder for `kind`, or `None` for the platform default. Paths
/// are stored as lossless native path keys, hex-encoded.
pub(crate) fn read_storage_location(
    connection: &Connection,
    kind: StorageKind,
) -> Result<Option<PathKey>, DbError> {
    let stored = setting(connection, kind.key(), None::<String>)?;
    Ok(stored.and_then(|value| {
        let key = decode_key(&value);
        if key.is_none() {
            tracing::warn!(setting = kind.key(), "invalid stored folder; using default");
        }
        key
    }))
}

fn setting<T: serde::de::DeserializeOwned>(
    connection: &Connection,
    key: &str,
    default: T,
) -> Result<T, DbError> {
    let mut statement = connection.prepare("SELECT value FROM settings WHERE key = ?1")?;
    let mut rows = statement.query([key])?;
    let Some(row) = rows.next()? else {
        return Ok(default);
    };
    let value: String = row.get(0)?;
    match serde_json::from_str(&value) {
        Ok(value) => Ok(value),
        Err(error) => {
            tracing::warn!(setting = key, %error, "invalid stored setting; using default");
            Ok(default)
        }
    }
}

pub(crate) fn read_settings(connection: &Connection) -> Result<Settings, DbError> {
    Ok(Settings {
        theme: setting(connection, "theme", Theme::System)?,
        language: setting(connection, "language", Language::System)?,
        backend: setting(connection, "backend", BackendPreference::Cpu)?,
        active_model_profile: setting(connection, "active_model_profile", None::<String>)?,
        analysis_paused: setting(connection, "analysis_paused", false)?,
        hash_streams: setting(connection, "hash_streams", None::<u32>)?,
    })
}

impl Database {
    pub fn settings(&self) -> Result<Settings, DbError> {
        read_settings(&self.connection)
    }

    pub fn update_settings(&mut self, patch: SettingsPatch) -> Result<Settings, DbError> {
        let transaction = self.connection.transaction()?;
        let put = |key: &str, value: serde_json::Value| -> Result<(), DbError> {
            transaction.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", params![key, value.to_string()])?;
            Ok(())
        };
        if let Some(value) = patch.theme {
            put("theme", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.language {
            put("language", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.backend {
            put("backend", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.active_model_profile {
            put("active_model_profile", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.analysis_paused {
            put("analysis_paused", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.hash_streams {
            put("hash_streams", serde_json::to_value(value)?)?;
        }
        transaction.commit()?;
        self.settings()
    }
}

impl Database {
    pub fn storage_location(&self, kind: StorageKind) -> Result<Option<PathKey>, DbError> {
        read_storage_location(&self.connection, kind)
    }

    /// Switch `kind` to the folder its files were just copied and verified
    /// into, repointing moved model files in the same transaction, so the
    /// setting never names a folder the profiles disagree with.
    pub fn complete_storage_move(
        &mut self,
        kind: StorageKind,
        folder: &PathKey,
        profiles: &[MovedModelProfile],
    ) -> Result<(), DbError> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET \
             value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                kind.key(),
                serde_json::Value::String(encode_key(folder)).to_string()
            ],
        )?;
        repoint_profiles(&transaction, profiles)?;
        transaction.commit()?;
        Ok(())
    }

    /// Record new locations for model files moved with their folder, such as
    /// when the data folder is renamed.
    pub fn repoint_model_profiles(
        &mut self,
        profiles: &[MovedModelProfile],
    ) -> Result<(), DbError> {
        let transaction = self.connection.transaction()?;
        repoint_profiles(&transaction, profiles)?;
        transaction.commit()?;
        Ok(())
    }
}

fn repoint_profiles(
    connection: &Connection,
    profiles: &[MovedModelProfile],
) -> Result<(), DbError> {
    for profile in profiles {
        let changed = connection.execute(
            "UPDATE model_profiles SET model_path_key = ?2, projector_path_key = ?3 WHERE id = ?1",
            params![
                profile.id,
                profile.model_path_key,
                profile.projector_path_key
            ],
        )?;
        if changed != 1 {
            return Err(DbError::InvalidStoredValue("model profile"));
        }
    }
    Ok(())
}

/// Lightroom Classic under Wine on Linux (ADR 0030): the prefix it runs in
/// and the desktop shortcut that starts it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightroomWine {
    pub prefix: PathKey,
    pub shortcut: Option<PathKey>,
}

const LIGHTROOM_WINE: &str = "lightroom_wine";

#[derive(Serialize, Deserialize)]
struct StoredLightroomWine {
    prefix: String,
    shortcut: Option<String>,
}

fn read_lightroom_wine(connection: &Connection) -> Result<Option<LightroomWine>, DbError> {
    let stored: Option<StoredLightroomWine> = setting(connection, LIGHTROOM_WINE, None)?;
    Ok(stored.and_then(|stored| {
        let wine = Some(LightroomWine {
            prefix: decode_key(&stored.prefix)?,
            shortcut: match stored.shortcut {
                Some(shortcut) => Some(decode_key(&shortcut)?),
                None => None,
            },
        });
        if wine.is_none() {
            tracing::warn!("invalid stored Lightroom Wine setup; ignoring it");
        }
        wine
    }))
}

impl Database {
    pub fn lightroom_wine(&self) -> Result<Option<LightroomWine>, DbError> {
        read_lightroom_wine(&self.connection)
    }

    /// Remember, or with `None` forget, where Lightroom runs under Wine.
    pub fn set_lightroom_wine(&mut self, wine: Option<&LightroomWine>) -> Result<(), DbError> {
        match wine {
            None => {
                self.connection
                    .execute("DELETE FROM settings WHERE key = ?1", [LIGHTROOM_WINE])?;
            }
            Some(wine) => {
                let stored = StoredLightroomWine {
                    prefix: encode_key(&wine.prefix),
                    shortcut: wine.shortcut.as_ref().map(encode_key),
                };
                self.connection.execute(
                    "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE \
                     SET value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                    params![LIGHTROOM_WINE, serde_json::to_string(&stored)?],
                )?;
            }
        }
        Ok(())
    }
}

impl PooledReader {
    pub fn settings(&self) -> Result<Settings, DbError> {
        read_settings(self)
    }

    pub fn lightroom_wine(&self) -> Result<Option<LightroomWine>, DbError> {
        read_lightroom_wine(self)
    }

    pub fn storage_location(&self, kind: StorageKind) -> Result<Option<PathKey>, DbError> {
        read_storage_location(self, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightroom_wine_round_trips_and_forgets() {
        let mut db = Database::open_in_memory_for_tests();
        assert_eq!(db.lightroom_wine().unwrap(), None);
        let wine = LightroomWine {
            prefix: PathKey::from_bytes(b"\x01/home/ana/Prefix".to_vec()),
            shortcut: Some(PathKey::from_bytes(b"\x01/home/ana/lr.desktop".to_vec())),
        };
        db.set_lightroom_wine(Some(&wine)).unwrap();
        assert_eq!(db.lightroom_wine().unwrap(), Some(wine.clone()));
        let without = LightroomWine {
            shortcut: None,
            ..wine
        };
        db.set_lightroom_wine(Some(&without)).unwrap();
        assert_eq!(db.lightroom_wine().unwrap(), Some(without));
        db.connection
            .execute(
                "UPDATE settings SET value = '{\"prefix\":\"zz\",\"shortcut\":null}' \
                 WHERE key = 'lightroom_wine'",
                [],
            )
            .unwrap();
        assert_eq!(
            db.lightroom_wine().unwrap(),
            None,
            "a damaged value is ignored"
        );
        db.set_lightroom_wine(None).unwrap();
        assert_eq!(db.lightroom_wine().unwrap(), None);
    }

    #[test]
    fn round_trip_and_invalid_fallback() {
        let mut db = Database::open_in_memory_for_tests();
        assert_eq!(db.settings().unwrap(), Settings::default());
        db.update_settings(SettingsPatch {
            theme: Some(Theme::Dark),
            language: Some(Language::Es),
            backend: Some(BackendPreference::Cuda),
            active_model_profile: Some(Some("bonsai".into())),
            analysis_paused: Some(true),
            hash_streams: Some(Some(6)),
        })
        .unwrap();
        assert_eq!(
            db.settings().unwrap(),
            Settings {
                theme: Theme::Dark,
                language: Language::Es,
                backend: BackendPreference::Cuda,
                active_model_profile: Some("bonsai".into()),
                analysis_paused: true,
                hash_streams: Some(6),
            }
        );
        db.update_settings(SettingsPatch {
            hash_streams: Some(None),
            ..SettingsPatch::default()
        })
        .unwrap();
        assert_eq!(db.settings().unwrap().hash_streams, None);
        db.connection
            .execute(
                "UPDATE settings SET value = 'invalid' WHERE key = 'theme'",
                [],
            )
            .unwrap();
        assert_eq!(db.settings().unwrap().theme, Theme::System);
        db.connection
            .execute(
                "UPDATE settings SET value = '\"fr\"' WHERE key = 'language'",
                [],
            )
            .unwrap();
        assert_eq!(db.settings().unwrap().language, Language::System);
    }

    fn profile(db: &mut Database, id: &str, model: &[u8]) {
        db.record_model_profile(&crate::ModelProfileRecord {
            id: id.into(),
            kind: "bonsai".into(),
            model_identity: "bonsai-27b".into(),
            model_path_key: model.to_vec(),
            projector_path_key: b"/old/mmproj.gguf".to_vec(),
            verified_at: String::new(),
        })
        .unwrap();
    }

    #[test]
    fn storage_locations_default_round_trip_and_repoint_models() {
        let mut db = Database::open_in_memory_for_tests();
        assert_eq!(db.storage_location(StorageKind::Cache).unwrap(), None);
        profile(&mut db, "bonsai", b"/old/model.gguf");
        let folder = PathKey::from_bytes(vec![0, 0xff, b'/', b'n']);
        db.complete_storage_move(
            StorageKind::Models,
            &folder,
            &[MovedModelProfile {
                id: "bonsai".into(),
                model_path_key: b"/new/model.gguf".to_vec(),
                projector_path_key: b"/new/mmproj.gguf".to_vec(),
            }],
        )
        .unwrap();
        assert_eq!(
            db.storage_location(StorageKind::Models).unwrap(),
            Some(folder)
        );
        assert_eq!(db.storage_location(StorageKind::Cache).unwrap(), None);
        let moved = &db.model_profiles().unwrap()[0];
        assert_eq!(moved.model_path_key, b"/new/model.gguf");
        assert_eq!(moved.projector_path_key, b"/new/mmproj.gguf");
    }

    #[test]
    fn storage_move_with_unknown_profile_changes_nothing() {
        let mut db = Database::open_in_memory_for_tests();
        let folder = PathKey::from_bytes(b"/cache".to_vec());
        let result = db.complete_storage_move(
            StorageKind::Cache,
            &folder,
            &[MovedModelProfile {
                id: "missing".into(),
                model_path_key: b"/m".to_vec(),
                projector_path_key: b"/p".to_vec(),
            }],
        );
        assert!(result.is_err());
        assert_eq!(db.storage_location(StorageKind::Cache).unwrap(), None);
    }

    #[test]
    fn repointing_models_keeps_the_chosen_folders() {
        let mut db = Database::open_in_memory_for_tests();
        profile(&mut db, "bonsai", b"/old/model.gguf");
        db.repoint_model_profiles(&[MovedModelProfile {
            id: "bonsai".into(),
            model_path_key: b"/new/model.gguf".to_vec(),
            projector_path_key: b"/new/mmproj.gguf".to_vec(),
        }])
        .unwrap();
        assert_eq!(db.storage_location(StorageKind::Models).unwrap(), None);
        assert_eq!(
            db.model_profiles().unwrap()[0].model_path_key,
            b"/new/model.gguf"
        );
    }

    #[test]
    fn invalid_stored_folder_falls_back_to_default() {
        let db = Database::open_in_memory_for_tests();
        db.connection
            .execute(
                "INSERT INTO settings(key, value) VALUES ('cache_dir', '\"zz\"')",
                [],
            )
            .unwrap();
        assert_eq!(db.storage_location(StorageKind::Cache).unwrap(), None);
    }
}
