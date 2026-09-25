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
    pub backend: BackendPreference,
    pub active_model_profile: Option<String>,
    pub analysis_paused: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SettingsPatch {
    pub theme: Option<Theme>,
    pub backend: Option<BackendPreference>,
    pub active_model_profile: Option<Option<String>>,
    pub analysis_paused: Option<bool>,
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
        backend: setting(connection, "backend", BackendPreference::Cpu)?,
        active_model_profile: setting(connection, "active_model_profile", None::<String>)?,
        analysis_paused: setting(connection, "analysis_paused", false)?,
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
        if let Some(value) = patch.backend {
            put("backend", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.active_model_profile {
            put("active_model_profile", serde_json::to_value(value)?)?;
        }
        if let Some(value) = patch.analysis_paused {
            put("analysis_paused", serde_json::to_value(value)?)?;
        }
        transaction.commit()?;
        self.settings()
    }
}

impl PooledReader {
    pub fn settings(&self) -> Result<Settings, DbError> {
        read_settings(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_invalid_fallback() {
        let mut db = Database::open_in_memory_for_tests();
        assert_eq!(db.settings().unwrap(), Settings::default());
        db.update_settings(SettingsPatch {
            theme: Some(Theme::Dark),
            backend: Some(BackendPreference::Cuda),
            active_model_profile: Some(Some("bonsai".into())),
            analysis_paused: Some(true),
        })
        .unwrap();
        assert_eq!(
            db.settings().unwrap(),
            Settings {
                theme: Theme::Dark,
                backend: BackendPreference::Cuda,
                active_model_profile: Some("bonsai".into()),
                analysis_paused: true
            }
        );
        db.connection
            .execute(
                "UPDATE settings SET value = 'invalid' WHERE key = 'theme'",
                [],
            )
            .unwrap();
        assert_eq!(db.settings().unwrap().theme, Theme::System);
    }
}
