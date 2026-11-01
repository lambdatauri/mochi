//! The `search_projection` job handler (plan §6.5): rebuilds the keyword,
//! category, and search rows of assets marked dirty by vocabulary rules,
//! analysis-plugin switches, and the scene pack's switch.

use mochi_db::{DatabaseWriter, ProjectionJob, projection_job_from_payload};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};

/// Assets rebuilt per write transaction, so other writes interleave.
const BATCH: usize = 200;

pub struct ProjectionJobHandler {
    writer: DatabaseWriter,
}

impl ProjectionJobHandler {
    #[must_use]
    pub fn new(writer: DatabaseWriter) -> Self {
        Self { writer }
    }
}

impl JobHandler for ProjectionJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        match projection_job_from_payload(&context.claim().payload_json) {
            Ok(ProjectionJob::DrainDirty) => loop {
                // Rebuilt batches are committed; the rest stays dirty and a
                // drain is queued again at the next start.
                if context.is_cancelled() {
                    return JobOutcome::Interrupted;
                }
                match self
                    .writer
                    .call_blocking(|db| db.drain_projection_dirty(BATCH))
                {
                    Ok(Ok(0)) => return JobOutcome::Completed,
                    Ok(Ok(_)) => {}
                    _ => return JobOutcome::Retry("could not rebuild the search index".to_owned()),
                }
            },
            // Nothing queues chunked bulk edits yet; they apply in one
            // transaction.
            Ok(ProjectionJob::ApplyBulkEdit { .. }) => {
                JobOutcome::Failed("chunked bulk edits are not supported".to_owned())
            }
            Err(_) => JobOutcome::Failed("invalid search index job".to_owned()),
        }
    }
}
