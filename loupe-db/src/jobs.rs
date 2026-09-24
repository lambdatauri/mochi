use loupe_core::JobKind;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::{Database, DbError};

const MAX_ATTEMPTS: i64 = 4; // Initial claim plus three retries.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Eq, PartialEq)]
pub struct JobClaim {
    pub id: Uuid,
    pub kind: JobKind,
    pub payload_json: String,
    pub attempt: u32,
    pub lease_expires_at: i64,
    pub lease_token: Uuid,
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
        let _: serde_json::Value = serde_json::from_str(payload_json)?;
        let proposed = Uuid::new_v4();
        self.connection.execute(
            "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(idempotency_key) DO NOTHING",
            params![
                proposed.to_string(),
                kind.as_str(),
                idempotency_key,
                payload_json,
                available_at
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

    /// Claim the oldest ready job within the serialized writer transaction.
    pub fn claim_job(&mut self, now: i64, lease_seconds: i64) -> Result<Option<JobClaim>, DbError> {
        if lease_seconds <= 0 {
            return Ok(None);
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidate: Option<(String, String, String, i64)> = transaction
            .query_row(
                "SELECT id, kind, payload_json, attempts FROM jobs \
                 WHERE state = 'queued' AND available_at <= ?1 \
                 ORDER BY available_at, id LIMIT 1",
                [now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((id, kind, payload_json, attempts)) = candidate else {
            transaction.commit()?;
            return Ok(None);
        };
        let kind =
            JobKind::from_stored(&kind).ok_or(DbError::InvalidStoredJobValue("jobs.kind"))?;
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
    pub fn fail_job(
        &mut self,
        claim: &JobClaim,
        now: i64,
        retryable: bool,
    ) -> Result<bool, DbError> {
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
                 lease_expires_at = NULL, lease_token = NULL, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE id = ?1",
                params![claim.id.to_string(), now.saturating_add(delay)],
            )?;
        } else {
            transaction.execute(
                "UPDATE jobs SET state = 'failed', lease_expires_at = NULL, lease_token = NULL, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
                [claim.id.to_string()],
            )?;
        }
        transaction.commit()?;
        Ok(true)
    }

    pub fn cancel_job(&mut self, id: Uuid) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "UPDATE jobs SET state = 'cancelled', lease_expires_at = NULL, lease_token = NULL, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE id = ?1 AND state IN ('queued', 'running')",
            [id.to_string()],
        )? == 1)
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
                _ => Err(DbError::InvalidStoredJobValue("jobs.state")),
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use loupe_core::JobKind;

    use crate::{Database, JobState};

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
        assert!(db.fail_job(&claim, 2, true).unwrap());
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
        assert!(!db.fail_job(&first, 6, true).unwrap());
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
            assert!(db.fail_job(&claim, time, true).unwrap());
            assert!(db.claim_job(time + delay - 1, 10).unwrap().is_none());
        }
        let final_claim = db.claim_job(7, 10).unwrap().unwrap();
        assert_eq!(final_claim.attempt, 4);
        assert!(db.fail_job(&final_claim, 7, true).unwrap());
        assert_eq!(db.job_state(id).unwrap(), Some(JobState::Failed));
    }
}
