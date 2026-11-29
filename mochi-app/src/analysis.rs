//! AI analysis: the verified setup read from SQLite and the `ai_analysis`
//! job handler (plan §6, §7.4). One image is analyzed at a time; the runtime
//! is a supervised `llama-server` child owned by [`InferenceService`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mochi_cache::PreviewCache;
use mochi_core::PathKey;
use mochi_core::plugins::{QuestionSet, Scores};
use mochi_core::preview::PreviewFormat;
use mochi_db::{
    Database, DatabaseWriter, DbError, MAX_JOB_ATTEMPTS, ModelProfileRecord, NewAnalysis,
    PreviewRecord, RuntimeRecord, analysis_asset_from_payload,
};
use mochi_indexer::WorkLimiter;
use mochi_inference::artifacts::{DEFAULT_MODEL_PROFILE_ID, MODELS, model_pin};
use mochi_inference::{
    Analysis, Backend, InferenceError, InferenceService, InferenceSetup, InstalledFile,
    InstalledRuntime, PROMPT_VERSION, RuntimeStatus,
};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::path_from_key;
use serde::{Deserialize, Serialize};

/// Job kinds that run a model: analyses, analysis-plugin questions, and
/// scene-pack embeddings, and animal detections. They pause, resume, and
/// cancel together.
pub const AI_JOB_KINDS: [mochi_core::JobKind; 4] = [
    mochi_core::JobKind::AiAnalysis,
    mochi_core::JobKind::AiPlugin,
    mochi_core::JobKind::VisionEmbedding,
    mochi_core::JobKind::AnimalDetection,
];

/// The model identity analyses are keyed by before any model is set up.
pub fn fallback_model_identity() -> &'static str {
    model_pin(DEFAULT_MODEL_PROFILE_ID).map_or("", |pin| pin.identity)
}

/// The profile new analyses use: the one the user chose, otherwise the
/// first set-up pinned model in order of preference, otherwise any other
/// set-up profile (ADR 0037).
pub fn resolve_active_profile<'a>(
    active: Option<&str>,
    profiles: &'a [ModelProfileRecord],
) -> Option<&'a ModelProfileRecord> {
    let by_id = |id: &str| profiles.iter().find(|profile| profile.id == id);
    active
        .and_then(by_id)
        .or_else(|| MODELS.iter().find_map(|pin| by_id(pin.profile_id)))
        .or_else(|| profiles.first())
}

/// Runs one analysis. [`InferenceService`] is the real implementation; tests
/// substitute a fake.
pub trait Analyzer: Send + Sync + 'static {
    fn analyze(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
    ) -> Result<(Analysis, Backend), InferenceError>;

    /// Ask an analysis plugin's yes/no questions (ADR 0025).
    fn ask(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
        set: &QuestionSet,
    ) -> Result<(Scores, Backend), InferenceError>;

    /// The runtime state. May block while an analysis is in progress.
    fn status(&self) -> RuntimeStatus;
}

/// The last known runtime state, readable without waiting for a running
/// analysis (the service holds its lock for the whole request). While a
/// request runs on the CPU, it shrinks the shared background budget so
/// hashing and previews do not starve it (ADR 0028).
#[derive(Default)]
pub struct RuntimeMonitor {
    state: Mutex<MonitorState>,
    limiter: Option<Arc<WorkLimiter>>,
}

#[derive(Default)]
struct MonitorState {
    status: RuntimeStatus,
    /// Requests in flight.
    busy: usize,
}

impl RuntimeMonitor {
    /// A monitor that shrinks `limiter` during CPU analysis.
    #[must_use]
    pub fn with_limiter(limiter: Arc<WorkLimiter>) -> Self {
        Self {
            state: Mutex::default(),
            limiter: Some(limiter),
        }
    }

    #[must_use]
    pub fn get(&self) -> RuntimeStatus {
        self.lock().status.clone()
    }

    pub fn set(&self, status: RuntimeStatus) {
        let mut state = self.lock();
        state.status = status;
        self.apply(&state);
    }

    /// Mark a model request in flight until the guard drops.
    #[must_use]
    pub fn busy(&self) -> BusyGuard<'_> {
        let mut state = self.lock();
        state.busy += 1;
        self.apply(&state);
        BusyGuard(self)
    }

    fn apply(&self, state: &MonitorState) {
        if let Some(limiter) = &self.limiter {
            let on_cpu = matches!(
                state.status,
                RuntimeStatus::Starting(Backend::Cpu)
                    | RuntimeStatus::Ready(Backend::Cpu)
                    | RuntimeStatus::FellBack { .. }
            );
            limiter.set_reduced(state.busy > 0 && on_cpu);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MonitorState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct BusyGuard<'a>(&'a RuntimeMonitor);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.busy -= 1;
        self.0.apply(&state);
    }
}

impl Analyzer for InferenceService {
    fn analyze(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
    ) -> Result<(Analysis, Backend), InferenceError> {
        InferenceService::analyze(self, setup, image)
    }

    fn ask(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
        set: &QuestionSet,
    ) -> Result<(Scores, Backend), InferenceError> {
        InferenceService::ask(self, setup, image, set)
    }

    fn status(&self) -> RuntimeStatus {
        InferenceService::status(self)
    }
}

/// An installed file as stored in `installed_runtimes.files_json`.
#[derive(Debug, Deserialize, Serialize)]
struct StoredFile {
    relative_path: String,
    sha256: String,
}

/// Serialize installed runtime files for [`RuntimeRecord::files_json`].
#[must_use]
pub fn files_json(files: &[InstalledFile]) -> String {
    let stored: Vec<_> = files
        .iter()
        .map(|file| StoredFile {
            relative_path: file.relative_path.clone(),
            sha256: file.sha256.clone(),
        })
        .collect();
    serde_json::to_string(&stored).expect("file lists serialize")
}

/// Why analysis cannot run yet, in words the interface can show.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SetupError {
    #[error("the AI model is not set up")]
    NoModel,
    #[error("no AI runtime is installed")]
    NoRuntime,
    #[error("the stored AI setup is invalid")]
    Invalid,
    #[error("the library could not be read")]
    Database,
}

impl From<DbError> for SetupError {
    fn from(_: DbError) -> Self {
        Self::Database
    }
}

/// Where setup files live on this machine.
#[derive(Clone, Debug)]
pub struct AiPaths {
    pub cache_root: PathBuf,
    pub logs_dir: PathBuf,
    /// Where Mochi keeps the models and archives it downloads itself.
    pub models_dir: PathBuf,
}

impl AiPaths {
    /// Resolve a cache-relative, `/`-separated directory.
    #[must_use]
    pub fn cache_dir(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.cache_root.clone(), |path, segment| path.join(segment))
    }

    /// Build the launch setup from what SQLite records as verified. The
    /// backend preference comes from settings; CPU stays available as the
    /// fallback whenever its runtime is installed.
    pub fn setup(&self, db: &Database) -> Result<(InferenceSetup, String), SetupError> {
        let settings = db.settings()?;
        let profiles = db.model_profiles()?;
        let profile = resolve_active_profile(settings.active_model_profile.as_deref(), &profiles)
            .cloned()
            .ok_or(SetupError::NoModel)?;
        // A pinned model runs with the image-token cap it was measured with.
        let image_max_tokens = model_pin(&profile.id).map_or(1024, |pin| pin.image_max_tokens);
        let path = |bytes: Vec<u8>| {
            path_from_key(&PathKey::from_bytes(bytes)).map_err(|_| SetupError::Invalid)
        };
        let runtimes = db
            .installed_runtimes()?
            .into_iter()
            .map(|record| self.runtime(&record))
            .collect::<Result<Vec<_>, _>>()?;
        if runtimes.is_empty() {
            return Err(SetupError::NoRuntime);
        }
        let preferred = match settings.backend {
            mochi_db::BackendPreference::Cpu => Backend::Cpu,
            mochi_db::BackendPreference::Cuda => Backend::Cuda,
        };
        Ok((
            InferenceSetup {
                model: path(profile.model_path_key)?,
                projector: path(profile.projector_path_key)?,
                image_max_tokens,
                preferred,
                runtimes,
                logs_dir: self.logs_dir.clone(),
            },
            profile.model_identity,
        ))
    }

    fn runtime(&self, record: &RuntimeRecord) -> Result<InstalledRuntime, SetupError> {
        let backend = Backend::parse(&record.backend).ok_or(SetupError::Invalid)?;
        let files: Vec<StoredFile> =
            serde_json::from_str(&record.files_json).map_err(|_| SetupError::Invalid)?;
        if record.rel_dir.split('/').any(|segment| {
            segment.is_empty() || segment == "." || segment == ".." || Path::new(segment).has_root()
        }) {
            return Err(SetupError::Invalid);
        }
        Ok(InstalledRuntime {
            backend,
            directory: self.cache_dir(&record.rel_dir),
            files: files
                .into_iter()
                .map(|file| InstalledFile {
                    relative_path: file.relative_path,
                    sha256: file.sha256,
                })
                .collect(),
        })
    }
}

/// Handles `ai_analysis` jobs: read the cached preview, analyze it, and
/// store the result as a new AI layer. User edits are never touched.
pub struct AnalysisJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    paths: AiPaths,
    analyzer: Arc<dyn Analyzer>,
    monitor: Arc<RuntimeMonitor>,
}

impl AnalysisJobHandler {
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

/// What the handler needs from SQLite before it runs the model.
struct Prepared {
    analyzed: bool,
    preview: Option<PreviewRecord>,
    setup: Result<(InferenceSetup, String), SetupError>,
}

/// The cached preview as the runtime can read it, and its SHA-256.
pub(crate) fn read_preview(
    cache: &PreviewCache,
    record: Option<PreviewRecord>,
) -> Result<(Vec<u8>, String), &'static str> {
    let Some(PreviewRecord::Ready { preview, .. }) = record else {
        return Err("the image has no preview yet");
    };
    if !cache.verify(&preview.path, &preview.image) {
        return Err("the cached preview is missing or changed");
    }
    let stored = std::fs::read(cache.resolve(&preview.path))
        .map_err(|_| "the cached preview could not be read")?;
    let image = model_image(&preview.path, stored)
        .map_err(|_| "the cached preview could not be decoded")?;
    Ok((image, preview.image.sha256))
}

pub(crate) fn retry_or_fail(context: &JobContext, message: &str) -> JobOutcome {
    if context.claim().attempt < MAX_JOB_ATTEMPTS {
        JobOutcome::Retry(message.to_owned())
    } else {
        JobOutcome::Failed(message.to_owned())
    }
}

impl JobHandler for AnalysisJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(asset_id) = analysis_asset_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid analysis job".to_owned());
        };
        let paths = self.paths.clone();
        let prepared = self.writer.call_blocking(move |db| {
            let setup = paths.setup(db);
            let identity = setup
                .as_ref()
                .map_or(fallback_model_identity(), |(_, identity)| identity.as_str())
                .to_owned();
            Ok::<_, DbError>(Prepared {
                analyzed: db.has_analysis(asset_id, &identity, PROMPT_VERSION)?,
                preview: db.preview(asset_id)?,
                setup,
            })
        });
        let prepared = match prepared {
            Ok(Ok(prepared)) => prepared,
            _ => return JobOutcome::Retry("could not read the asset".to_owned()),
        };
        // Idempotent: an earlier run already stored this model's analysis.
        if prepared.analyzed {
            return JobOutcome::Completed;
        }
        let (setup, model_identity) = match prepared.setup {
            Ok(setup) => setup,
            Err(error) => return JobOutcome::Failed(error.to_string()),
        };
        let (image, sha256) = match read_preview(&self.cache, prepared.preview) {
            Ok(read) => read,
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
        let result = self.analyzer.analyze(&setup, &image);
        self.monitor.set(self.analyzer.status());
        drop(busy);
        let (analysis, backend) = match result {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(%error, "analysis failed");
                return retry_or_fail(context, &error.to_string());
            }
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::debug!(backend = backend.as_str(), duration_ms, "analysis finished");
        let stored = self.writer.call_blocking(move |db| {
            db.record_analysis(
                asset_id,
                &NewAnalysis {
                    model_identity: &model_identity,
                    prompt_version: PROMPT_VERSION,
                    preview_sha256: Some(&sha256),
                    description: &analysis.description,
                    tags: &analysis.tags,
                    categories: &analysis.categories,
                    duration_ms,
                },
            )
        });
        match stored {
            // A finished image is kept even when the user stopped the run.
            Ok(Ok(_)) => JobOutcome::Completed,
            // Its folder index was deleted while the image was being analyzed.
            Ok(Err(DbError::UnknownAsset)) => JobOutcome::Completed,
            _ => JobOutcome::Retry("could not store the analysis".to_owned()),
        }
    }
}

/// The preview as the runtime can read it. `llama-server` cannot decode WebP,
/// so a WebP preview is decoded and sent as lossless PNG; a JPEG preview
/// from before ADR 0011 is sent unchanged.
pub fn model_image(
    path: &mochi_core::CacheRelativePath,
    bytes: Vec<u8>,
) -> Result<Vec<u8>, image::ImageError> {
    if PreviewFormat::of_path(path.as_str()) != Some(PreviewFormat::Webp) {
        return Ok(bytes);
    }
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)?;
    let mut png = Vec::new();
    decoded
        .to_rgb8()
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(png)
}

/// The model identity of the active profile, if it has been set up.
pub fn active_model_identity(db: &Database) -> Result<Option<String>, DbError> {
    let active = db.settings()?.active_model_profile;
    let profiles = db.model_profiles()?;
    Ok(resolve_active_profile(active.as_deref(), &profiles)
        .map(|profile| profile.model_identity.clone()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mochi_core::StorageMedium::SolidState;
    use mochi_indexer::{Work, WorkLimiter, WorkLimits};
    use mochi_inference::{Backend, RuntimeStatus};

    use super::{RuntimeMonitor, model_image};

    fn profile(id: &str) -> mochi_db::ModelProfileRecord {
        mochi_db::ModelProfileRecord {
            id: id.to_owned(),
            kind: "bonsai".to_owned(),
            model_identity: format!("{id}-identity"),
            model_path_key: Vec::new(),
            projector_path_key: Vec::new(),
            verified_at: String::new(),
        }
    }

    #[test]
    fn the_chosen_profile_wins_then_the_preferred_pinned_model() {
        use super::resolve_active_profile;
        let id = |active: Option<&str>, profiles: &[mochi_db::ModelProfileRecord]| {
            resolve_active_profile(active, profiles).map(|profile| profile.id.clone())
        };
        let both = [profile("bonsai-27b-q1_0"), profile("qwen3vl-2b-q4_k_m")];
        assert_eq!(id(None, &both).as_deref(), Some("qwen3vl-2b-q4_k_m"));
        assert_eq!(
            id(Some("bonsai-27b-q1_0"), &both).as_deref(),
            Some("bonsai-27b-q1_0")
        );
        // A chosen profile that is gone falls back instead of failing.
        assert_eq!(
            id(Some("removed"), &both).as_deref(),
            Some("qwen3vl-2b-q4_k_m")
        );
        assert_eq!(
            id(None, &[profile("bonsai-27b-q1_0")]).as_deref(),
            Some("bonsai-27b-q1_0")
        );
        assert_eq!(id(None, &[profile("custom")]).as_deref(), Some("custom"));
        assert_eq!(id(None, &[]), None);
    }

    /// Permits the limiter grants right now, up to eight.
    fn free(limiter: &WorkLimiter) -> usize {
        let held: Vec<_> = (0..8)
            .map_while(|_| limiter.try_acquire(Work::Hash, 1, SolidState))
            .collect();
        held.len()
    }

    #[test]
    fn cpu_analysis_shrinks_background_work_only_while_a_request_runs() {
        let limiter = Arc::new(WorkLimiter::new(WorkLimits::with_streams(8)));
        let monitor = RuntimeMonitor::with_limiter(limiter.clone());
        monitor.set(RuntimeStatus::Ready(Backend::Cpu));
        assert_eq!(free(&limiter), 8, "an idle runtime keeps the full budget");
        let busy = monitor.busy();
        assert_eq!(free(&limiter), WorkLimits::MIN_STREAMS);
        drop(busy);
        assert_eq!(free(&limiter), 8);
        monitor.set(RuntimeStatus::Ready(Backend::Cuda));
        let busy = monitor.busy();
        assert_eq!(free(&limiter), 8, "GPU analysis leaves the processor free");
        monitor.set(RuntimeStatus::FellBack { reason: "x".into() });
        assert_eq!(free(&limiter), WorkLimits::MIN_STREAMS);
        drop(busy);
    }
    use mochi_core::CacheRelativePath;

    #[test]
    fn webp_previews_reach_the_model_as_png_and_jpegs_unchanged() {
        let image =
            image::RgbImage::from_fn(8, 6, |x, y| image::Rgb([x as u8 * 30, y as u8 * 40, 7]));
        let mut webp = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut webp),
                image::ImageFormat::WebP,
            )
            .unwrap();
        let path = CacheRelativePath::parse("previews/v/ab/a.webp").unwrap();
        let png = model_image(&path, webp).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(decoded, image, "lossless WebP decodes to the same pixels");

        let jpeg = CacheRelativePath::parse("previews/v/ab/a.jpg").unwrap();
        assert_eq!(
            model_image(&jpeg, b"\xff\xd8\xff".to_vec()).unwrap(),
            b"\xff\xd8\xff"
        );
        let broken = CacheRelativePath::parse("previews/v/ab/b.webp").unwrap();
        assert!(model_image(&broken, b"not webp".to_vec()).is_err());
    }
}
