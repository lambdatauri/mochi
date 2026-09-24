//! Persistent job queue contract. SQLite is authoritative; runners only
//! project its state into in-memory work.

use std::future::Future;

use uuid::Uuid;

use crate::JobKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// A leased job. Every state change must present the lease token, so a
/// worker whose lease expired or was cancelled cannot overwrite newer state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobClaim {
    pub id: Uuid,
    pub kind: JobKind,
    pub payload_json: String,
    pub attempt: u32,
    pub lease_expires_at: i64,
    pub lease_token: Uuid,
}

/// Asynchronous access to the job queue. Times are seconds in the queue's
/// clock. Methods returning `bool` report whether the claim still held.
pub trait JobRepository: Clone + Send + Sync + 'static {
    type Error: std::error::Error + Send + Sync + 'static;

    fn claim_job_of_kind(
        &self,
        kind: JobKind,
        now: i64,
        lease_seconds: i64,
    ) -> impl Future<Output = Result<Option<JobClaim>, Self::Error>> + Send;

    fn renew_lease(
        &self,
        claim: JobClaim,
        now: i64,
        lease_seconds: i64,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    fn complete_job(
        &self,
        claim: JobClaim,
        now: i64,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Record a failure; retryable failures are requeued with backoff until
    /// the attempt limit. `error` must already be free of private data.
    fn fail_job(
        &self,
        claim: JobClaim,
        now: i64,
        retryable: bool,
        error: String,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Return interrupted work to the queue without consuming an attempt.
    fn release_job(
        &self,
        claim: JobClaim,
        now: i64,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    fn recover_expired_leases(
        &self,
        now: i64,
    ) -> impl Future<Output = Result<usize, Self::Error>> + Send;
}
