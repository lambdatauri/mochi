//! AI analysis bookkeeping: verified model and runtime records, analysis
//! requests for a scope of logical assets, and progress (plan §6.3, §7.4).

use loupe_core::JobKind;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};
use uuid::Uuid;

use crate::filter::{LibraryFilter, where_clause};
use crate::{Database, DbError, JobOrigin, PooledReader};

/// A verified model. Paths are native path keys; the files stay where the
/// user keeps them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelProfileRecord {
    pub id: String,
    pub kind: String,
    pub model_identity: String,
    pub model_path_key: Vec<u8>,
    pub projector_path_key: Vec<u8>,
    pub verified_at: String,
}

/// A verified runtime installed under the cache.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeRecord {
    pub backend: String,
    pub artifact_id: String,
    /// Cache-relative directory.
    pub rel_dir: String,
    /// Installed files and their SHA-256, as written by the application.
    pub files_json: String,
    pub verified_at: String,
}

/// What an analysis request did, per logical asset.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AnalysisRequest {
    pub queued: u64,
    pub already_analyzed: u64,
    pub already_queued: u64,
}

/// The analysis job currently running, if any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunningAnalysis {
    pub asset_id: Uuid,
    /// When the job was claimed (UTC).
    pub started_at: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AnalysisProgress {
    pub queued: u64,
    pub running: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub completed: u64,
    pub current: Option<RunningAnalysis>,
    /// Mean duration of the most recent analyses, for rate and ETA.
    pub recent_mean_ms: Option<u64>,
}

/// Analyses averaged for the processing rate.
const RATE_WINDOW: i64 = 20;

fn analysis_key(asset_id: Uuid, model_identity: &str, prompt_version: &str) -> String {
    format!("ai_analysis:{asset_id}:{model_identity}:{prompt_version}")
}

/// The asset an `ai_analysis` job targets.
pub fn analysis_asset_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        asset_id: String,
    }

    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.asset_id)?)
}

fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// Logical assets matching `filter`, at most `max` of them, in browse order.
fn matching_asset_ids(
    connection: &Connection,
    filter: &LibraryFilter,
    max: u32,
) -> Result<Vec<Uuid>, DbError> {
    let mut values = Vec::new();
    let predicate = where_clause(filter, None, &mut values);
    values.push(i64::from(max).into());
    let sql = format!(
        "SELECT a.id FROM content_assets a WHERE {predicate} \
         ORDER BY a.discovered_at, a.id LIMIT ?{}",
        values.len()
    );
    let mut statement = connection.prepare(&sql)?;
    let ids = statement
        .query_map(params_from_iter(values.iter()), |row| {
            row.get::<_, String>(0)
        })?
        .map(|id| Ok(Uuid::parse_str(&id?)?))
        .collect::<Result<_, DbError>>()?;
    Ok(ids)
}

fn model_profiles(connection: &Connection) -> Result<Vec<ModelProfileRecord>, DbError> {
    let mut statement = connection.prepare(
        "SELECT id, kind, model_identity, model_path_key, projector_path_key, verified_at \
         FROM model_profiles ORDER BY id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(ModelProfileRecord {
            id: row.get(0)?,
            kind: row.get(1)?,
            model_identity: row.get(2)?,
            model_path_key: row.get(3)?,
            projector_path_key: row.get(4)?,
            verified_at: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn installed_runtimes(connection: &Connection) -> Result<Vec<RuntimeRecord>, DbError> {
    let mut statement = connection.prepare(
        "SELECT backend, artifact_id, rel_dir, files_json, verified_at \
         FROM installed_runtimes ORDER BY backend",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(RuntimeRecord {
            backend: row.get(0)?,
            artifact_id: row.get(1)?,
            rel_dir: row.get(2)?,
            files_json: row.get(3)?,
            verified_at: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn analysis_progress(connection: &Connection) -> Result<AnalysisProgress, DbError> {
    let kind = JobKind::AiAnalysis.as_str();
    let (queued, running, failed, cancelled, completed): (i64, i64, i64, i64, i64) = connection
        .query_row(
            "SELECT COALESCE(SUM(state = 'queued'), 0), COALESCE(SUM(state = 'running'), 0), \
             COALESCE(SUM(state = 'failed'), 0), COALESCE(SUM(state = 'cancelled'), 0), \
             COALESCE(SUM(state = 'completed'), 0) FROM jobs WHERE kind = ?1",
            [kind],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    let current = connection
        .query_row(
            "SELECT payload_json, updated_at FROM jobs WHERE kind = ?1 AND state = 'running' \
             ORDER BY updated_at LIMIT 1",
            [kind],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .and_then(|(payload, started_at)| {
            Some(RunningAnalysis {
                asset_id: analysis_asset_from_payload(&payload).ok()?,
                started_at,
            })
        });
    let recent_mean_ms: Option<f64> = connection.query_row(
        "SELECT AVG(duration_ms) FROM \
         (SELECT duration_ms FROM analyses ORDER BY completed_at DESC LIMIT ?1)",
        [RATE_WINDOW],
        |row| row.get(0),
    )?;
    Ok(AnalysisProgress {
        queued: count(queued),
        running: count(running),
        failed: count(failed),
        cancelled: count(cancelled),
        completed: count(completed),
        current,
        // Durations are whole milliseconds well inside u64.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        recent_mean_ms: recent_mean_ms.map(|mean| mean.round() as u64),
    })
}

impl Database {
    /// Record a model verified just now, replacing an earlier record with the
    /// same id. `verified_at` is set by SQLite and the given value is ignored.
    pub fn record_model_profile(&mut self, profile: &ModelProfileRecord) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT INTO model_profiles \
             (id, kind, model_identity, model_path_key, projector_path_key, verified_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
             ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, \
             model_identity = excluded.model_identity, \
             model_path_key = excluded.model_path_key, \
             projector_path_key = excluded.projector_path_key, \
             verified_at = excluded.verified_at",
            params![
                profile.id,
                profile.kind,
                profile.model_identity,
                profile.model_path_key,
                profile.projector_path_key,
            ],
        )?;
        Ok(())
    }

    /// Record a runtime verified just now for its backend, replacing the
    /// earlier one. `verified_at` is set by SQLite.
    pub fn record_runtime(&mut self, runtime: &RuntimeRecord) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT INTO installed_runtimes (backend, artifact_id, rel_dir, files_json, verified_at) \
             VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
             ON CONFLICT(backend) DO UPDATE SET artifact_id = excluded.artifact_id, \
             rel_dir = excluded.rel_dir, files_json = excluded.files_json, \
             verified_at = excluded.verified_at",
            params![
                runtime.backend,
                runtime.artifact_id,
                runtime.rel_dir,
                runtime.files_json,
            ],
        )?;
        Ok(())
    }

    pub fn model_profiles(&self) -> Result<Vec<ModelProfileRecord>, DbError> {
        model_profiles(&self.connection)
    }

    pub fn installed_runtimes(&self) -> Result<Vec<RuntimeRecord>, DbError> {
        installed_runtimes(&self.connection)
    }

    /// Whether this asset already has an analysis for the model and prompt.
    pub fn has_analysis(
        &self,
        asset_id: Uuid,
        model_identity: &str,
        prompt_version: &str,
    ) -> Result<bool, DbError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM analyses \
             WHERE asset_id = ?1 AND model_identity = ?2 AND prompt_version = ?3)",
            params![asset_id.to_string(), model_identity, prompt_version],
            |row| row.get(0),
        )?)
    }

    /// Queue one analysis job per logical asset for the model and prompt
    /// (plan §7.4). Idempotent: analyzed assets are skipped, queued or
    /// running jobs are kept, and a cancelled or failed job is queued again.
    pub fn request_analysis(
        &mut self,
        asset_ids: &[Uuid],
        model_identity: &str,
        prompt_version: &str,
        origin: JobOrigin,
        now: i64,
    ) -> Result<AnalysisRequest, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut request = AnalysisRequest::default();
        let mut seen = std::collections::HashSet::new();
        for &asset_id in asset_ids {
            if !seen.insert(asset_id) {
                continue;
            }
            let asset = asset_id.to_string();
            let known: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM content_assets WHERE id = ?1)",
                [&asset],
                |row| row.get(0),
            )?;
            if !known {
                return Err(DbError::UnknownAsset);
            }
            let analyzed: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM analyses \
                 WHERE asset_id = ?1 AND model_identity = ?2 AND prompt_version = ?3)",
                params![asset, model_identity, prompt_version],
                |row| row.get(0),
            )?;
            if analyzed {
                request.already_analyzed += 1;
                continue;
            }
            let key = analysis_key(asset_id, model_identity, prompt_version);
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT state FROM jobs WHERE idempotency_key = ?1",
                    [&key],
                    |row| row.get(0),
                )
                .optional()?;
            match existing.as_deref() {
                Some("queued" | "running") => request.already_queued += 1,
                Some(_) => {
                    transaction.execute(
                        "UPDATE jobs SET state = 'queued', attempts = 0, available_at = ?2, \
                         lease_expires_at = NULL, lease_token = NULL, last_error = NULL, \
                         origin = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                         WHERE idempotency_key = ?1",
                        params![key, now, origin_name(origin)],
                    )?;
                    request.queued += 1;
                }
                None => {
                    let payload = serde_json::json!({ "asset_id": asset }).to_string();
                    transaction.execute(
                        "INSERT INTO jobs (id, kind, idempotency_key, payload_json, available_at, origin) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            Uuid::new_v4().to_string(),
                            JobKind::AiAnalysis.as_str(),
                            key,
                            payload,
                            now,
                            origin_name(origin),
                        ],
                    )?;
                    request.queued += 1;
                }
            }
        }
        transaction.commit()?;
        Ok(request)
    }
}

const fn origin_name(origin: JobOrigin) -> &'static str {
    match origin {
        JobOrigin::User => "user",
        JobOrigin::Automatic => "automatic",
    }
}

impl PooledReader {
    pub fn model_profiles(&self) -> Result<Vec<ModelProfileRecord>, DbError> {
        model_profiles(self)
    }

    pub fn installed_runtimes(&self) -> Result<Vec<RuntimeRecord>, DbError> {
        installed_runtimes(self)
    }

    pub fn analysis_progress(&self) -> Result<AnalysisProgress, DbError> {
        analysis_progress(self)
    }

    /// Logical assets matching `filter`, for freezing a filter scope.
    pub fn matching_asset_ids(
        &self,
        filter: &LibraryFilter,
        max: u32,
    ) -> Result<Vec<Uuid>, DbError> {
        matching_asset_ids(self, filter, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewAnalysis;
    use crate::test_support::{key, register};

    const MODEL: &str = "model@1";
    const PROMPT: &str = "prompt-v1";

    fn job_states(db: &Database) -> Vec<(String, String, i64)> {
        let mut statement = db
            .connection
            .prepare("SELECT state, origin, attempts FROM jobs WHERE kind = 'ai_analysis' ORDER BY rowid")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn requests_are_idempotent_per_logical_asset() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let a = register(&mut db, source, "a.raw", 1, 0);
        let b = register(&mut db, source, "b.raw", 2, 0);

        let first = db
            .request_analysis(&[a, a, b], MODEL, PROMPT, JobOrigin::User, 10)
            .unwrap();
        assert_eq!(first.queued, 2);
        let again = db
            .request_analysis(&[a, b], MODEL, PROMPT, JobOrigin::User, 11)
            .unwrap();
        assert_eq!(again.already_queued, 2);
        assert_eq!(again.queued, 0);

        db.record_analysis(
            b,
            &NewAnalysis {
                model_identity: MODEL,
                prompt_version: PROMPT,
                preview_sha256: None,
                description: "a tree",
                tags: &["tree".to_owned()],
                categories: &["nature".to_owned()],
                duration_ms: 4000,
            },
        )
        .unwrap();
        db.cancel_jobs_of_kind(JobKind::AiAnalysis, None).unwrap();
        let after_cancel = db
            .request_analysis(&[a, b], MODEL, PROMPT, JobOrigin::User, 12)
            .unwrap();
        assert_eq!(after_cancel.queued, 1, "the cancelled job is queued again");
        assert_eq!(after_cancel.already_analyzed, 1);
        assert_eq!(job_states(&db)[0], ("queued".into(), "user".into(), 0));

        assert!(matches!(
            db.request_analysis(&[Uuid::new_v4()], MODEL, PROMPT, JobOrigin::User, 13),
            Err(DbError::UnknownAsset)
        ));
    }

    #[test]
    fn progress_reports_counts_the_running_image_and_recent_rate() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let a = register(&mut db, source, "a.raw", 1, 0);
        let b = register(&mut db, source, "b.raw", 2, 0);
        db.request_analysis(&[a, b], MODEL, PROMPT, JobOrigin::User, 10)
            .unwrap();
        let claim = db
            .claim_job_of_kind(JobKind::AiAnalysis, 10, 60)
            .unwrap()
            .unwrap();
        for (asset, ms) in [(a, 1000), (b, 3000)] {
            db.record_analysis(
                asset,
                &NewAnalysis {
                    model_identity: "other@1",
                    prompt_version: PROMPT,
                    preview_sha256: None,
                    description: "",
                    tags: &[],
                    categories: &["other".to_owned()],
                    duration_ms: ms,
                },
            )
            .unwrap();
        }
        let progress = analysis_progress(&db.connection).unwrap();
        assert_eq!((progress.queued, progress.running), (1, 1));
        assert_eq!(
            progress.current.map(|current| current.asset_id),
            Some(analysis_asset_from_payload(&claim.payload_json).unwrap())
        );
        assert_eq!(progress.recent_mean_ms, Some(2000));
    }

    #[test]
    fn filter_scopes_resolve_to_visible_logical_assets() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let ids: Vec<_> = (1..=3)
            .map(|n| register(&mut db, source, &format!("{n}.raw"), n, 0))
            .collect();
        let all = matching_asset_ids(&db.connection, &LibraryFilter::default(), 10).unwrap();
        assert_eq!(all.len(), 3);
        assert!(ids.iter().all(|id| all.contains(id)));
        assert_eq!(
            matching_asset_ids(&db.connection, &LibraryFilter::default(), 2)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn setup_records_round_trip_and_replace() {
        let mut db = Database::open_in_memory_for_tests();
        let mut profile = ModelProfileRecord {
            id: "bonsai".into(),
            kind: "bonsai".into(),
            model_identity: MODEL.into(),
            model_path_key: vec![1, 2],
            projector_path_key: vec![3],
            verified_at: String::new(),
        };
        db.record_model_profile(&profile).unwrap();
        profile.model_path_key = vec![9];
        db.record_model_profile(&profile).unwrap();
        let stored = db.model_profiles().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].model_path_key, [9]);
        assert!(stored[0].verified_at.ends_with('Z'));
        let runtime = RuntimeRecord {
            backend: "cpu".into(),
            artifact_id: "cpu-runtime".into(),
            rel_dir: "runtimes/cpu-runtime".into(),
            files_json: "[]".into(),
            verified_at: String::new(),
        };
        db.record_runtime(&runtime).unwrap();
        let stored = db.installed_runtimes().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(
            (&stored[0].rel_dir, &stored[0].files_json),
            (&runtime.rel_dir, &runtime.files_json)
        );
    }
}
