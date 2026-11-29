//! The `ai_plugin` job handler (ADR 0025): asks a question plugin's yes/no
//! questions about one image on the shared inference runtime and stores the
//! probabilities. Tags are derived from them in the projection.

use std::sync::Arc;
use std::time::Instant;

use mochi_cache::PreviewCache;
use mochi_core::plugins::PluginKind;
use mochi_db::{DatabaseWriter, DbError, plugin_job_from_payload};
use mochi_inference::RuntimeStatus;
use mochi_jobs::{JobContext, JobHandler, JobOutcome};

use crate::analysis::{AiPaths, Analyzer, RuntimeMonitor, read_preview, retry_or_fail};

pub struct PluginJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    paths: AiPaths,
    analyzer: Arc<dyn Analyzer>,
    monitor: Arc<RuntimeMonitor>,
}

impl PluginJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        paths: AiPaths,
        analyzer: Arc<dyn Analyzer>,
        monitor: Arc<RuntimeMonitor>,
    ) -> Self {
        Self {
            writer,
            cache,
            paths,
            analyzer,
            monitor,
        }
    }
}

impl JobHandler for PluginJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(job) = plugin_job_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid plugin job".to_owned());
        };
        let Some(plugin) = mochi_core::plugins::plugin(&job.plugin_id) else {
            return JobOutcome::Failed("unknown analysis plugin".to_owned());
        };
        let PluginKind::Questions(set) = &plugin.kind else {
            // Computed plugins never queue jobs.
            return JobOutcome::Completed;
        };
        let paths = self.paths.clone();
        let plugin_id = plugin.id;
        let asset_id = job.asset_id;
        let prepared = self.writer.call_blocking(move |db| {
            let setup = paths.setup(db);
            let identity = setup
                .as_ref()
                .map_or(
                    crate::analysis::fallback_model_identity(),
                    |(_, identity)| identity.as_str(),
                )
                .to_owned();
            let done = !db.plugin_applies(asset_id, plugin_id)?
                || db.has_plugin_result(asset_id, plugin_id, &identity)?;
            Ok::<_, DbError>((done, db.preview(asset_id)?, setup))
        });
        let (done, preview, setup) = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(DbError::UnknownAsset)) => return JobOutcome::Completed,
            _ => return JobOutcome::Retry("could not read the asset".to_owned()),
        };
        // Already answered for this model, switched off, or the image's
        // current analysis no longer shows the plugin's subject.
        if done {
            return JobOutcome::Completed;
        }
        let (setup, model_identity) = match setup {
            Ok(setup) => setup,
            Err(error) => return JobOutcome::Failed(error.to_string()),
        };
        let image = match read_preview(&self.cache, preview) {
            Ok((image, _)) => image,
            Err(message) => return retry_or_fail(context, message),
        };
        if context.is_cancelled() {
            return JobOutcome::Interrupted;
        }
        if matches!(
            self.monitor.get(),
            RuntimeStatus::Stopped | RuntimeStatus::Failed { .. }
        ) {
            self.monitor.set(RuntimeStatus::Starting(setup.preferred));
        }
        let started = Instant::now();
        let busy = self.monitor.busy();
        let result = self.analyzer.ask(&setup, &image, set);
        self.monitor.set(self.analyzer.status());
        drop(busy);
        let scores = match result {
            Ok((scores, _)) => scores,
            Err(error) => {
                tracing::warn!(%error, plugin = plugin_id, "plugin questions failed");
                return retry_or_fail(context, &error.to_string());
            }
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stored = self.writer.call_blocking(move |db| {
            db.record_plugin_result(asset_id, plugin_id, &model_identity, &scores, duration_ms)
        });
        match stored {
            Ok(Ok(())) => JobOutcome::Completed,
            Ok(Err(DbError::UnknownAsset)) => JobOutcome::Completed,
            _ => JobOutcome::Retry("could not store the plugin result".to_owned()),
        }
    }
}
