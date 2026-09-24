//! Persisted runtime capability probes (implementation plan §2.3).

use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Database, DbError};

/// Every input that invalidates a probe when it changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProbeKey<'a> {
    pub capability_fingerprint: &'a str,
    pub matrix_version: u64,
    pub backend: &'a str,
    pub runtime_artifact: &'a str,
    pub model_artifact: &'a str,
    pub projector_artifact: &'a str,
    pub prompt_version: &'a str,
    pub app_version: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeOutcome {
    Passed,
    Failed,
    TimedOut,
}

impl ProbeOutcome {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
        }
    }

    fn from_stored(value: &str) -> Option<Self> {
        Some(match value {
            "passed" => Self::Passed,
            "failed" => Self::Failed,
            "timed_out" => Self::TimedOut,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityProbe {
    /// Signed support row the probe was eligible under; `None` for unverified devices.
    pub support_row_id: Option<String>,
    pub outcome: ProbeOutcome,
    pub duration_ms: u64,
    pub images_per_hour: Option<f64>,
    /// Sanitized diagnostic; never raw model output or user paths.
    pub diagnostic: Option<String>,
}

impl Database {
    pub fn record_capability_probe(
        &mut self,
        key: &ProbeKey<'_>,
        probe: &CapabilityProbe,
    ) -> Result<Uuid, DbError> {
        let id = Uuid::new_v4();
        self.connection.execute(
            "INSERT INTO capability_probes(id, capability_fingerprint, matrix_version, \
             support_row_id, backend, runtime_artifact, model_artifact, projector_artifact, \
             prompt_version, app_version, outcome, duration_ms, images_per_hour, diagnostic) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                id.to_string(),
                key.capability_fingerprint,
                i64::try_from(key.matrix_version).map_err(|_| DbError::GenerationOutOfRange)?,
                probe.support_row_id,
                key.backend,
                key.runtime_artifact,
                key.model_artifact,
                key.projector_artifact,
                key.prompt_version,
                key.app_version,
                probe.outcome.as_str(),
                i64::try_from(probe.duration_ms).unwrap_or(i64::MAX),
                probe.images_per_hour,
                probe.diagnostic,
            ],
        )?;
        Ok(id)
    }

    /// The most recent probe for exactly this key. A probe recorded under any
    /// other fingerprint, matrix, artifact, prompt, or app version never applies.
    pub fn latest_capability_probe(
        &self,
        key: &ProbeKey<'_>,
    ) -> Result<Option<CapabilityProbe>, DbError> {
        let Ok(matrix_version) = i64::try_from(key.matrix_version) else {
            return Ok(None);
        };
        let row = self
            .connection
            .query_row(
                "SELECT support_row_id, outcome, duration_ms, images_per_hour, diagnostic \
                 FROM capability_probes WHERE capability_fingerprint = ?1 \
                 AND matrix_version = ?2 AND backend = ?3 AND runtime_artifact = ?4 \
                 AND model_artifact = ?5 AND projector_artifact = ?6 \
                 AND prompt_version = ?7 AND app_version = ?8 \
                 ORDER BY probed_at DESC, rowid DESC LIMIT 1",
                params![
                    key.capability_fingerprint,
                    matrix_version,
                    key.backend,
                    key.runtime_artifact,
                    key.model_artifact,
                    key.projector_artifact,
                    key.prompt_version,
                    key.app_version,
                ],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<f64>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        row.map(
            |(support_row_id, outcome, duration_ms, images_per_hour, diagnostic)| {
                Ok(CapabilityProbe {
                    support_row_id,
                    outcome: ProbeOutcome::from_stored(&outcome)
                        .ok_or(DbError::InvalidStoredValue("capability_probes.outcome"))?,
                    duration_ms: u64::try_from(duration_ms).map_err(|_| {
                        DbError::InvalidStoredValue("capability_probes.duration_ms")
                    })?,
                    images_per_hour,
                    diagnostic,
                })
            },
        )
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::{CapabilityProbe, ProbeKey, ProbeOutcome};
    use crate::Database;

    fn key() -> ProbeKey<'static> {
        ProbeKey {
            capability_fingerprint: "cap-1",
            matrix_version: 3,
            backend: "cuda",
            runtime_artifact: "runtime-sha",
            model_artifact: "model-sha",
            projector_artifact: "projector-sha",
            prompt_version: "v1",
            app_version: "0.1.0",
        }
    }

    fn probe(outcome: ProbeOutcome) -> CapabilityProbe {
        CapabilityProbe {
            support_row_id: Some("win-cuda-sm89".to_owned()),
            outcome,
            duration_ms: 1200,
            images_per_hour: Some(900.0),
            diagnostic: None,
        }
    }

    #[test]
    fn latest_probe_is_returned_for_the_exact_key_only() {
        let mut database = Database::open_in_memory_for_tests();
        assert_eq!(database.latest_capability_probe(&key()).unwrap(), None);
        database
            .record_capability_probe(&key(), &probe(ProbeOutcome::Failed))
            .unwrap();
        database
            .record_capability_probe(&key(), &probe(ProbeOutcome::Passed))
            .unwrap();
        assert_eq!(
            database.latest_capability_probe(&key()).unwrap(),
            Some(probe(ProbeOutcome::Passed))
        );

        for changed in [
            ProbeKey {
                capability_fingerprint: "cap-2",
                ..key()
            },
            ProbeKey {
                matrix_version: 4,
                ..key()
            },
            ProbeKey {
                backend: "cpu",
                ..key()
            },
            ProbeKey {
                runtime_artifact: "other",
                ..key()
            },
            ProbeKey {
                model_artifact: "other",
                ..key()
            },
            ProbeKey {
                projector_artifact: "other",
                ..key()
            },
            ProbeKey {
                prompt_version: "v2",
                ..key()
            },
            ProbeKey {
                app_version: "0.2.0",
                ..key()
            },
        ] {
            assert_eq!(database.latest_capability_probe(&changed).unwrap(), None);
        }
    }

    #[test]
    fn invalid_probe_values_are_rejected_by_the_schema() {
        let mut database = Database::open_in_memory_for_tests();
        let empty_backend = ProbeKey {
            backend: "",
            ..key()
        };
        assert!(
            database
                .record_capability_probe(&empty_backend, &probe(ProbeOutcome::Passed))
                .is_err()
        );
        let zero_rate = CapabilityProbe {
            images_per_hour: Some(0.0),
            ..probe(ProbeOutcome::Passed)
        };
        assert!(
            database
                .record_capability_probe(&key(), &zero_rate)
                .is_err()
        );
    }
}
