use mochi_core::{JobClaim, JobKind, JobState};
use rusqlite::{
    Connection, OptionalExtension, TransactionBehavior, params, params_from_iter, types::Value,
};
use uuid::Uuid;

use crate::{Database, DbError};

/// Claims a job may consume: the initial claim plus three retries.
pub const MAX_JOB_ATTEMPTS: u32 = 4;
const MAX_ATTEMPTS: i64 = MAX_JOB_ATTEMPTS as i64;

/// Stored failure reasons are truncated to this many characters.
const MAX_ERROR_CHARS: usize = 1000;

/// Claims skip scan and hash jobs of sources whose indexing is paused, and
/// hash jobs of offline sources, which wait for the folder to return rather
/// than fail. Scans of offline sources stay claimable so a rescan can bring
/// the folder back online. Other kinds keep running for those sources.
const NOT_PAUSED: &str = "NOT (jobs.kind IN ('source_reconciliation', 'full_file_hashing') \
     AND EXISTS (SELECT 1 FROM library_sources s \
     WHERE s.id = json_extract(jobs.payload_json, '$.source_id') \
     AND (s.indexing_paused = 1 \
     OR (jobs.kind = 'full_file_hashing' AND s.availability = 'offline'))))";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobOrigin {
    User,
    Automatic,
}
impl JobOrigin {
    const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Automatic => "automatic",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobTarget {
    pub asset_id: Option<Uuid>,
    pub source_id: Option<Uuid>,
    /// The file a hashing job reads, relative to its source.
    pub display_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobCursor {
    pub updated_at: String,
    pub id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobRow {
    pub id: Uuid,
    pub kind: JobKind,
    pub state: JobState,
    pub attempts: u32,
    pub max_attempts: u32,
    pub created_at: String,
    pub updated_at: String,
    pub lease_expires_at: Option<i64>,
    pub last_error: Option<String>,
    pub origin: JobOrigin,
    pub target: JobTarget,
}
impl JobRow {
    pub fn cursor(&self) -> JobCursor {
        JobCursor {
            updated_at: self.updated_at.clone(),
            id: self.id,
        }
    }
}

fn parse_target(payload: &str) -> JobTarget {
    let parsed: Option<serde_json::Value> = serde_json::from_str(payload).ok();
    let id = |key| {
        parsed
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(serde_json::Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
    };
    JobTarget {
        asset_id: id("asset_id"),
        source_id: id("source_id"),
        display_path: parsed
            .as_ref()
            .and_then(|value| value.get("display_path"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    }
}

type StoredJobRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    Option<i64>,
    Option<String>,
    String,
    String,
);

pub(crate) fn list_jobs(
    connection: &Connection,
    states: &[JobState],
    after: Option<&JobCursor>,
    limit: u32,
) -> Result<Vec<JobRow>, DbError> {
    let mut values: Vec<Value> = Vec::new();
    let mut slots = Vec::new();
    for state in states {
        let value = match state {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        };
        values.push(value.to_owned().into());
        slots.push(format!("?{}", values.len()));
    }
    let mut sql = "SELECT id, kind, state, attempts, created_at, updated_at, lease_expires_at, last_error, origin, payload_json FROM jobs WHERE 1 = 1".to_owned();
    if !slots.is_empty() {
        sql.push_str(&format!(" AND state IN ({})", slots.join(",")));
    }
    if let Some(cursor) = after {
        values.push(cursor.updated_at.clone().into());
        let timestamp = values.len();
        values.push(cursor.id.to_string().into());
        let id = values.len();
        sql.push_str(&format!(" AND (updated_at, id) < (?{timestamp}, ?{id})"));
    }
    values.push(i64::from(limit.clamp(1, 200)).into());
    sql.push_str(&format!(
        " ORDER BY updated_at DESC, id DESC LIMIT ?{}",
        values.len()
    ));
    let raw: Vec<StoredJobRow> = connection
        .prepare(&sql)?
        .query_map(params_from_iter(values.iter()), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    raw.into_iter()
        .map(
            |(
                id,
                kind,
                state,
                attempts,
                created_at,
                updated_at,
                lease_expires_at,
                last_error,
                origin,
                payload,
            )| {
                Ok(JobRow {
                    id: Uuid::parse_str(&id)?,
                    kind: JobKind::from_stored(&kind)
                        .ok_or(DbError::InvalidStoredValue("jobs.kind"))?,
                    state: match state.as_str() {
                        "queued" => JobState::Queued,
                        "running" => JobState::Running,
                        "completed" => JobState::Completed,
                        "failed" => JobState::Failed,
                        "cancelled" => JobState::Cancelled,
                        _ => return Err(DbError::InvalidStoredValue("jobs.state")),
                    },
                    attempts: u32::try_from(attempts)
                        .map_err(|_| DbError::InvalidStoredValue("jobs.attempts"))?,
                    max_attempts: MAX_JOB_ATTEMPTS,
                    created_at,
                    updated_at,
                    lease_expires_at,
                    last_error,
                    origin: match origin.as_str() {
                        "user" => JobOrigin::User,
                        "automatic" => JobOrigin::Automatic,
                        _ => return Err(DbError::InvalidStoredValue("jobs.origin")),
                    },
                    target: parse_target(&payload),
                })
            },
        )
        .collect()
}

impl crate::PooledReader {
    pub fn list_jobs(
        &self,
        states: &[JobState],
        after: Option<&JobCursor>,
        limit: u32,
    ) -> Result<Vec<JobRow>, DbError> {
        list_jobs(self, states, after, limit)
    }
}

/// The source whose oldest queued hash job runs next: the one with the
/// fewest running hash jobs, so every folder with work keeps a worker even
/// when another, older folder has a long queue. Paused and offline sources
/// are skipped. `+s.id` drops the column's affinity so the expression index
/// `jobs_source_claim` applies.
fn fair_hash_source(connection: &Connection, now: i64) -> Result<Option<String>, DbError> {
    Ok(connection
        .query_row(
            "SELECT s.id FROM library_sources s \
             WHERE s.indexing_paused = 0 AND s.availability != 'offline' \
             AND EXISTS (SELECT 1 FROM jobs j WHERE j.kind = 'full_file_hashing' \
              AND json_extract(j.payload_json, '$.source_id') = +s.id \
              AND j.state = 'queued' AND j.available_at <= ?1) \
             ORDER BY (SELECT COUNT(*) FROM jobs j WHERE j.kind = 'full_file_hashing' \
              AND json_extract(j.payload_json, '$.source_id') = +s.id \
              AND j.state = 'running'), s.created_at, s.rowid LIMIT 1",
            [now],
            |row| row.get(0),
        )
        .optional()?)
}

impl Database {
    /// Persist a job once; repeated scheduling with the same key returns the same ID.
    pub fn enqueue_job(
        &mut self,
        kind: JobKind,
        idempotency_key: &str,
        payload_json: &str,
        available_at: i64,
    ) -> Result<Uuid, DbError> {
        self.enqueue_job_with_origin(
            kind,
            idempotency_key,
            payload_json,
            available_at,
            JobOrigin::Automatic,
        )
    }

    pub fn enqueue_job_with_origin(
        &mut self,
        kind: JobKind,
        idempotency_key: &str,
        payload_json: &str,
        available_at: i64,
        origin: JobOrigin,
    ) -> Result<Uuid, DbError> {
        let _: serde_json::Value = serde_json::from_str(payload_json)?;
        let proposed = Uuid::new_v4();
        self.connection.execute(
            "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at, origin, \
             progress_bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, json_extract(?4, '$.byte_length')) \
             ON CONFLICT(idempotency_key) DO NOTHING",
            params![
                proposed.to_string(),
                kind.as_str(),
                idempotency_key,
                payload_json,
                available_at,
                origin.as_str()
            ],
        )?;
        let (id, stored_kind, stored_payload): (String, String, String) =
            self.connection.query_row(
                "SELECT id, kind, payload_json FROM jobs WHERE idempotency_key = ?1",
                [idempotency_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        if stored_kind != kind.as_str() || stored_payload != payload_json {
            return Err(DbError::IdempotencyConflict);
        }
        Ok(Uuid::parse_str(&id)?)
    }

    /// Claim the earliest-queued ready job of any kind.
    pub fn claim_job(&mut self, now: i64, lease_seconds: i64) -> Result<Option<JobClaim>, DbError> {
        self.claim(None, now, lease_seconds)
    }

    /// Claim the oldest ready job of `kind`, so each kind keeps its own concurrency bound.
    pub fn claim_job_of_kind(
        &mut self,
        kind: JobKind,
        now: i64,
        lease_seconds: i64,
    ) -> Result<Option<JobClaim>, DbError> {
        self.claim(Some(kind), now, lease_seconds)
    }

    fn claim(
        &mut self,
        kind: Option<JobKind>,
        now: i64,
        lease_seconds: i64,
    ) -> Result<Option<JobClaim>, DbError> {
        if lease_seconds <= 0 {
            return Ok(None);
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Separate statements keep each on its index.
        let read =
            |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
        let candidate: Option<(String, String, String, i64)> = match kind {
            Some(JobKind::FullFileHashing) => match fair_hash_source(&transaction, now)? {
                Some(source) => transaction.query_row(
                    "SELECT id, kind, payload_json, attempts FROM jobs \
                         WHERE kind = 'full_file_hashing' \
                         AND json_extract(payload_json, '$.source_id') = ?2 \
                         AND state = 'queued' AND available_at <= ?1 \
                         ORDER BY available_at, rowid LIMIT 1",
                    params![now, source],
                    read,
                ),
                // Jobs of a removed source are still claimed, oldest first,
                // so their workers can complete them.
                None => transaction.query_row(
                    &format!(
                        "SELECT id, kind, payload_json, attempts FROM jobs \
                             WHERE kind = 'full_file_hashing' AND state = 'queued' \
                             AND available_at <= ?1 AND {NOT_PAUSED} \
                             ORDER BY available_at, rowid LIMIT 1"
                    ),
                    [now],
                    read,
                ),
            },
            Some(kind) => transaction.query_row(
                &format!(
                    "SELECT id, kind, payload_json, attempts FROM jobs \
                     WHERE kind = ?2 AND state = 'queued' AND available_at <= ?1 \
                     AND {NOT_PAUSED} ORDER BY available_at, rowid LIMIT 1"
                ),
                params![now, kind.as_str()],
                read,
            ),
            None => transaction.query_row(
                &format!(
                    "SELECT id, kind, payload_json, attempts FROM jobs \
                     WHERE state = 'queued' AND available_at <= ?1 \
                     AND {NOT_PAUSED} ORDER BY available_at, rowid LIMIT 1"
                ),
                [now],
                read,
            ),
        }
        .optional()?;
        let Some((id, kind, payload_json, attempts)) = candidate else {
            transaction.commit()?;
            return Ok(None);
        };
        let kind = JobKind::from_stored(&kind).ok_or(DbError::InvalidStoredValue("jobs.kind"))?;
        let lease_expires_at = now.saturating_add(lease_seconds);
        let lease_token = Uuid::new_v4();
        transaction.execute(
            "UPDATE jobs SET state = 'running', attempts = attempts + 1, \
             lease_expires_at = ?2, lease_token = ?3, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1",
            params![id, lease_expires_at, lease_token.to_string()],
        )?;
        transaction.commit()?;
        Ok(Some(JobClaim {
            id: Uuid::parse_str(&id)?,
            kind,
            payload_json,
            attempt: (attempts + 1) as u32,
            lease_expires_at,
            lease_token,
        }))
    }

    pub fn renew_lease(
        &mut self,
        claim: &JobClaim,
        now: i64,
        lease_seconds: i64,
    ) -> Result<bool, DbError> {
        if lease_seconds <= 0 {
            return Ok(false);
        }
        Ok(self.connection.execute(
            "UPDATE jobs SET lease_expires_at = ?3, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND lease_token = ?2 AND state = 'running' \
             AND lease_expires_at > ?4",
            params![
                claim.id.to_string(),
                claim.lease_token.to_string(),
                now.saturating_add(lease_seconds),
                now
            ],
        )? == 1)
    }

    pub fn complete_job(&mut self, claim: &JobClaim, now: i64) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = 'completed', lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND lease_token = ?2 AND state = 'running' \
             AND lease_expires_at > ?3",
            params![claim.id.to_string(), claim.lease_token.to_string(), now],
        )? == 1)
    }

    /// Retry transient failures at 1, 2, then 4 seconds; stop after four claims.
    /// `error` must already be sanitized; it is stored for display.
    pub fn fail_job(
        &mut self,
        claim: &JobClaim,
        now: i64,
        retryable: bool,
        error: &str,
    ) -> Result<bool, DbError> {
        let error: String = error.chars().take(MAX_ERROR_CHARS).collect();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let attempts: Option<i64> = transaction
            .query_row(
                "SELECT attempts FROM jobs WHERE id = ?1 AND lease_token = ?2 \
                 AND state = 'running' AND lease_expires_at > ?3",
                params![claim.id.to_string(), claim.lease_token.to_string(), now],
                |row| row.get(0),
            )
            .optional()?;
        let Some(attempts) = attempts else {
            transaction.commit()?;
            return Ok(false);
        };
        if retryable && attempts < MAX_ATTEMPTS {
            let delay = 1_i64 << (attempts - 1).clamp(0, 20);
            transaction.execute(
                "UPDATE jobs SET state = 'queued', available_at = ?2, \
                 lease_expires_at = NULL, lease_token = NULL, last_error = ?3, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE id = ?1",
                params![claim.id.to_string(), now.saturating_add(delay), error],
            )?;
        } else {
            transaction.execute(
                "UPDATE jobs SET state = 'failed', lease_expires_at = NULL, lease_token = NULL, \
                 last_error = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
                params![claim.id.to_string(), error],
            )?;
        }
        transaction.commit()?;
        Ok(true)
    }

    /// Requeue work interrupted by shutdown without consuming its attempt.
    pub fn release_job(&mut self, claim: &JobClaim, now: i64) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = 'queued', available_at = ?3, \
             attempts = MAX(attempts - 1, 0), lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND lease_token = ?2 AND state = 'running' \
             AND lease_expires_at > ?3",
            params![claim.id.to_string(), claim.lease_token.to_string(), now],
        )? == 1)
    }

    pub fn last_job_error(&self, id: Uuid) -> Result<Option<String>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT last_error FROM jobs WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn cancel_job(&mut self, id: Uuid) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = 'cancelled', lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND state IN ('queued', 'running')",
            [id.to_string()],
        )? == 1)
    }

    /// Cancel only the still-held running claim. The consumed attempt remains recorded.
    pub fn cancel_claimed_job(&mut self, claim: &JobClaim, now: i64) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = 'cancelled', lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND lease_token = ?2 AND state = 'running' \
             AND lease_expires_at > ?3",
            params![claim.id.to_string(), claim.lease_token.to_string(), now],
        )? == 1)
    }

    /// Cancel queued jobs of a kind, optionally only those targeting the given
    /// assets. Running jobs are left to the runner's cooperative cancellation.
    pub fn cancel_jobs_of_kind(
        &mut self,
        kind: JobKind,
        asset_ids: Option<&[Uuid]>,
    ) -> Result<usize, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut count = 0;
        match asset_ids {
            None => {
                count = transaction.execute("UPDATE jobs SET state = 'cancelled', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE state = 'queued' AND kind = ?1", [kind.as_str()])?;
            }
            Some(ids) => {
                for id in ids {
                    count += transaction.execute("UPDATE jobs SET state = 'cancelled', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE state = 'queued' AND kind = ?1 AND json_extract(payload_json, '$.asset_id') = ?2", params![kind.as_str(),id.to_string()])?;
                }
            }
        }
        transaction.commit()?;
        Ok(count)
    }

    /// Requeue expired work after a crash. A claim consumes one attempt.
    pub fn recover_expired_leases(&mut self, now: i64) -> Result<usize, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = CASE WHEN attempts >= ?2 THEN 'failed' ELSE 'queued' END, \
             available_at = ?1, lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE state = 'running' AND lease_expires_at <= ?1",
            params![now, MAX_ATTEMPTS],
        )?)
    }

    /// Jobs that are queued or running, of any kind (the dashboard's queue depth).
    pub fn count_unfinished_jobs(&self) -> Result<u64, DbError> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM jobs WHERE state IN ('queued', 'running')",
            [],
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|_| DbError::InvalidStoredValue("jobs"))
    }

    /// Jobs of `kind` ever persisted, in any state.
    pub fn count_jobs(&self, kind: JobKind) -> Result<u64, DbError> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM jobs WHERE kind = ?1",
            [kind.as_str()],
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|_| DbError::InvalidStoredValue("jobs"))
    }

    pub fn job_state(&self, id: Uuid) -> Result<Option<JobState>, DbError> {
        let state: Option<String> = self
            .connection
            .query_row(
                "SELECT state FROM jobs WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        state
            .map(|value| match value.as_str() {
                "queued" => Ok(JobState::Queued),
                "running" => Ok(JobState::Running),
                "completed" => Ok(JobState::Completed),
                "failed" => Ok(JobState::Failed),
                "cancelled" => Ok(JobState::Cancelled),
                _ => Err(DbError::InvalidStoredValue("jobs.state")),
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::{JobKind, JobState};
    use uuid::Uuid;

    use crate::{Database, DbError};

    fn memory_db() -> Database {
        Database::from_connection(rusqlite::Connection::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn idempotent_claim_complete_and_cancel() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::FullFileHashing, "hash:one", "{}", 100)
            .unwrap();
        assert_eq!(
            id,
            db.enqueue_job(JobKind::FullFileHashing, "hash:one", "{}", 100)
                .unwrap()
        );
        assert!(db.claim_job(99, 10).unwrap().is_none());
        let claim = db.claim_job(100, 10).unwrap().unwrap();
        assert_eq!(claim.id, id);
        assert_eq!(claim.attempt, 1);
        assert_eq!(claim.lease_expires_at, 110);
        assert!(db.renew_lease(&claim, 105, 10).unwrap());
        assert!(db.complete_job(&claim, 106).unwrap());
        assert!(!db.complete_job(&claim, 106).unwrap());
        assert!(!db.cancel_job(id).unwrap());
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Completed));
    }

    #[test]
    fn expired_lease_requeues_then_exhausts_attempts() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::AiAnalysis, "analysis:one", "{}", 0)
            .unwrap();
        for attempt in 1..=4 {
            let claim = db.claim_job(attempt * 10, 5).unwrap().unwrap();
            assert_eq!(claim.attempt, attempt as u32);
            assert_eq!(db.recover_expired_leases(attempt * 10 + 4).unwrap(), 0);
            assert_eq!(db.recover_expired_leases(attempt * 10 + 5).unwrap(), 1);
        }
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Failed));
    }

    #[test]
    fn retry_backoff_and_cancellation() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::PreviewGeneration, "preview:one", "{}", 0)
            .unwrap();
        let claim = db.claim_job(0, 10).unwrap().unwrap();
        assert!(db.fail_job(&claim, 2, true, "busy").unwrap());
        assert!(db.claim_job(2, 10).unwrap().is_none());
        let second_claim = db.claim_job(3, 10).unwrap().unwrap();
        assert_eq!(second_claim.attempt, 2);
        assert!(db.cancel_job(id).unwrap());
        assert!(!db.complete_job(&second_claim, 4).unwrap());
        assert_eq!(db.recover_expired_leases(100).unwrap(), 0);
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Cancelled));
    }

    #[test]
    fn stale_worker_cannot_complete_reclaimed_job() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::FullFileHashing, "hash:stale", "{}", 0)
            .unwrap();
        let first = db.claim_job(0, 5).unwrap().unwrap();
        assert_eq!(db.recover_expired_leases(5).unwrap(), 1);
        let second = db.claim_job(5, 5).unwrap().unwrap();
        assert_ne!(first.lease_token, second.lease_token);
        assert!(!db.complete_job(&first, 6).unwrap());
        assert!(!db.fail_job(&first, 6, true, "stale").unwrap());
        assert!(db.complete_job(&second, 6).unwrap());
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Completed));
    }

    #[test]
    fn duplicate_key_with_different_payload_is_rejected() {
        let mut db = memory_db();
        db.enqueue_job(JobKind::AiAnalysis, "analysis:one", "{}", 0)
            .unwrap();
        assert!(matches!(
            db.enqueue_job(
                JobKind::AiAnalysis,
                "analysis:one",
                "{\"different\":true}",
                0
            ),
            Err(crate::DbError::IdempotencyConflict)
        ));
    }

    #[test]
    fn transient_failures_use_three_backoffs_then_stop() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::AiAnalysis, "analysis:retry", "{}", 0)
            .unwrap();
        for (time, delay, attempt) in [(0, 1, 1), (1, 2, 2), (3, 4, 3)] {
            let claim = db.claim_job(time, 10).unwrap().unwrap();
            assert_eq!(claim.attempt, attempt);
            assert!(db.fail_job(&claim, time, true, "busy").unwrap());
            assert!(db.claim_job(time + delay - 1, 10).unwrap().is_none());
        }
        let final_claim = db.claim_job(7, 10).unwrap().unwrap();
        assert_eq!(final_claim.attempt, 4);
        assert!(db.fail_job(&final_claim, 7, true, "still busy").unwrap());
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Failed));
        assert_eq!(
            db.last_job_error(id).unwrap().as_deref(),
            Some("still busy")
        );
    }

    #[test]
    fn claims_can_be_limited_to_one_kind() {
        let mut db = memory_db();
        let preview = db
            .enqueue_job(JobKind::PreviewGeneration, "preview:a", "{}", 0)
            .unwrap();
        let hash = db
            .enqueue_job(JobKind::FullFileHashing, "hash:a", "{}", 1)
            .unwrap();
        let claim = db
            .claim_job_of_kind(JobKind::FullFileHashing, 5, 10)
            .unwrap()
            .unwrap();
        assert_eq!(claim.id, hash);
        assert!(
            db.claim_job_of_kind(JobKind::FullFileHashing, 5, 10)
                .unwrap()
                .is_none()
        );
        assert_eq!(db.claim_job(5, 10).unwrap().unwrap().id, preview);
    }

    #[test]
    fn paused_sources_keep_their_scan_and_hash_jobs_queued() {
        let mut db = memory_db();
        let paused = db
            .add_source(&crate::test_support::key("/paused"), "/paused")
            .unwrap();
        let other = db
            .add_source(&crate::test_support::key("/other"), "/other")
            .unwrap();
        let payload = |source: Uuid| format!(r#"{{"source_id":"{source}"}}"#);
        db.enqueue_job(
            JobKind::SourceReconciliation,
            "scan-paused",
            &payload(paused),
            0,
        )
        .unwrap();
        db.enqueue_job(
            JobKind::PreviewGeneration,
            "preview-paused",
            &payload(paused),
            0,
        )
        .unwrap();
        let other_scan = db
            .enqueue_job(
                JobKind::SourceReconciliation,
                "scan-other",
                &payload(other),
                0,
            )
            .unwrap();
        db.set_source_indexing_paused(paused, true).unwrap();
        assert!(db.source_indexing_paused(paused).unwrap());

        let claim = db
            .claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
            .unwrap()
            .unwrap();
        assert_eq!(claim.id, other_scan);
        assert!(
            db.claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
                .unwrap()
                .is_none()
        );
        // Other kinds for the paused source keep running.
        assert_eq!(
            db.claim_job(0, 60).unwrap().unwrap().kind,
            JobKind::PreviewGeneration
        );
        assert!(db.claim_job(0, 60).unwrap().is_none());

        db.set_source_indexing_paused(paused, false).unwrap();
        assert!(
            db.claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            db.set_source_indexing_paused(Uuid::new_v4(), true),
            Err(DbError::UnknownSource)
        ));
    }

    #[test]
    fn offline_sources_hold_hash_jobs_but_not_scans() {
        let mut db = memory_db();
        let source = db
            .add_source(&crate::test_support::key("/e/photos"), "/e/photos")
            .unwrap();
        let payload = format!(r#"{{"source_id":"{source}"}}"#);
        db.enqueue_job(JobKind::FullFileHashing, "hash-offline", &payload, 0)
            .unwrap();
        db.enqueue_job(JobKind::SourceReconciliation, "scan-offline", &payload, 0)
            .unwrap();
        db.mark_source_unreachable(source).unwrap();

        assert!(
            db.claim_job_of_kind(JobKind::FullFileHashing, 0, 60)
                .unwrap()
                .is_none()
        );
        let scan = db
            .claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
            .unwrap()
            .unwrap();
        db.complete_job(&scan, 1).unwrap();
        db.begin_source_scan(source).unwrap();
        assert!(
            db.claim_job_of_kind(JobKind::FullFileHashing, 0, 60)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn released_job_is_requeued_without_consuming_an_attempt() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::FullFileHashing, "hash:release", "{}", 0)
            .unwrap();
        let claim = db.claim_job(0, 10).unwrap().unwrap();
        assert!(db.release_job(&claim, 1).unwrap());
        assert!(!db.release_job(&claim, 1).unwrap());
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Queued));
        assert_eq!(db.claim_job(1, 10).unwrap().unwrap().attempt, 1);
    }

    #[test]
    fn stored_errors_are_truncated() {
        let mut db = memory_db();
        let id = db
            .enqueue_job(JobKind::AiAnalysis, "analysis:long", "{}", 0)
            .unwrap();
        let claim = db.claim_job(0, 10).unwrap().unwrap();
        assert!(db.fail_job(&claim, 0, false, &"é".repeat(5000)).unwrap());
        assert_eq!(
            db.last_job_error(id).unwrap().unwrap().chars().count(),
            1000
        );
    }

    #[test]
    fn ready_jobs_are_claimed_in_queue_order() {
        let mut db = memory_db();
        let ids: Vec<_> = (0..20)
            .map(|index| {
                db.enqueue_job(JobKind::FullFileHashing, &format!("hash:{index}"), "{}", 0)
                    .unwrap()
            })
            .collect();
        let claimed: Vec<_> = (0..20)
            .map(|_| {
                db.claim_job_of_kind(JobKind::FullFileHashing, 0, 10)
                    .unwrap()
                    .unwrap()
                    .id
            })
            .collect();
        assert_eq!(claimed, ids);
    }
    #[test]
    fn listing_pages_and_cancellation_preserve_running_jobs() {
        use super::{JobOrigin, list_jobs};
        let mut db = memory_db();
        let asset = uuid::Uuid::new_v4();
        let a = db
            .enqueue_job_with_origin(
                JobKind::AiAnalysis,
                "analysis:a",
                &format!(r#"{{"asset_id":"{asset}"}}"#),
                0,
                JobOrigin::User,
            )
            .unwrap();
        let b = db
            .enqueue_job(JobKind::AiAnalysis, "analysis:b", "{}", 0)
            .unwrap();
        let c = db
            .enqueue_job(JobKind::AiAnalysis, "analysis:c", "{}", 0)
            .unwrap();
        assert_eq!(list_jobs(&db.connection, &[], None, 10).unwrap().len(), 3);
        let first = list_jobs(&db.connection, &[JobState::Queued], None, 2).unwrap();
        assert_eq!(first.len(), 2);
        let second = list_jobs(
            &db.connection,
            &[JobState::Queued],
            Some(&first[1].cursor()),
            2,
        )
        .unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(
            first
                .iter()
                .chain(&second)
                .map(|v| v.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
        let user = first.iter().chain(&second).find(|v| v.id == a).unwrap();
        assert_eq!(user.origin, JobOrigin::User);
        assert_eq!(user.target.asset_id, Some(asset));
        let claim = db.claim_job(0, 10).unwrap().unwrap();
        assert_eq!(claim.id, a);
        assert_eq!(
            db.cancel_jobs_of_kind(JobKind::AiAnalysis, Some(&[asset]))
                .unwrap(),
            0
        );
        assert_eq!(
            db.cancel_jobs_of_kind(JobKind::AiAnalysis, None).unwrap(),
            2
        );
        assert_eq!(db.job_state(a).unwrap(), Some(JobState::Running));
        assert_eq!(db.job_state(b).unwrap(), Some(JobState::Cancelled));
        assert_eq!(db.job_state(c).unwrap(), Some(JobState::Cancelled));
    }

    #[test]
    fn job_targets_carry_the_hashed_file() {
        let target = super::parse_target(
            r#"{"source_id":"6f1c2c2e-4c1f-4a8e-9e0b-7f9d1d1b1a11","display_path":"2026/a.cr3"}"#,
        );
        assert!(target.source_id.is_some());
        assert_eq!(target.display_path.as_deref(), Some("2026/a.cr3"));
        assert_eq!(super::parse_target("not json").display_path, None);
    }

    fn queue_hashes(db: &mut Database, source: Uuid, names: std::ops::Range<u32>) {
        use mochi_core::{HashRequest, LocationRepository};

        for index in names {
            let name = format!("{index}.arw");
            db.enqueue_hash(
                &HashRequest {
                    source_id: source,
                    relative_path: crate::test_support::key(&name),
                    display_path: name,
                    generation: 1,
                    byte_length: Some(1),
                },
                0,
            )
            .unwrap();
        }
    }

    fn claimed_source(db: &mut Database) -> Option<String> {
        let claim = db
            .claim_job_of_kind(JobKind::FullFileHashing, 10, 60)
            .unwrap()?;
        let payload: serde_json::Value = serde_json::from_str(&claim.payload_json).unwrap();
        Some(payload["source_id"].as_str().unwrap().to_owned())
    }

    #[test]
    fn hashing_claims_share_workers_between_folders() {
        let mut db = Database::open_in_memory_for_tests();
        let first = db
            .add_source(&crate::test_support::key("/a"), "/a")
            .unwrap();
        let second = db
            .add_source(&crate::test_support::key("/b"), "/b")
            .unwrap();
        // The first folder's long queue is older than the second's.
        queue_hashes(&mut db, first, 0..50);
        queue_hashes(&mut db, second, 50..60);
        let claimed: Vec<String> = (0..4).map(|_| claimed_source(&mut db).unwrap()).collect();
        let (first, second) = (first.to_string(), second.to_string());
        assert_eq!(
            claimed,
            [first.clone(), second.clone(), first.clone(), second.clone()]
        );

        // A paused folder keeps no worker; the other takes them all.
        db.set_source_indexing_paused(Uuid::parse_str(&second).unwrap(), true)
            .unwrap();
        assert!((0..3).all(|_| claimed_source(&mut db).as_ref() == Some(&first)));
    }

    #[test]
    fn hashing_jobs_of_a_removed_folder_are_still_claimed() {
        let mut db = Database::open_in_memory_for_tests();
        db.enqueue_job(
            JobKind::FullFileHashing,
            "orphan",
            r#"{"source_id":"00000000-0000-0000-0000-000000000009","generation":1}"#,
            0,
        )
        .unwrap();
        assert_eq!(
            claimed_source(&mut db).as_deref(),
            Some("00000000-0000-0000-0000-000000000009")
        );
    }

    #[test]
    fn hashing_claims_stay_fast_with_long_queues() {
        let directory = tempfile::tempdir().unwrap();
        let mut db = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let first = db
            .add_source(&crate::test_support::key("/a"), "/a")
            .unwrap();
        let second = db
            .add_source(&crate::test_support::key("/b"), "/b")
            .unwrap();
        queue_hashes(&mut db, first, 0..30_000);
        queue_hashes(&mut db, second, 30_000..50_000);
        let started = std::time::Instant::now();
        for _ in 0..100 {
            claimed_source(&mut db).unwrap();
        }
        let elapsed = started.elapsed();
        // Generous for slow CI; index seeks keep a claim well under a millisecond.
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "{elapsed:?}"
        );
    }
}
