//! The scene pack in the app (plan §6.7, ADR 0029): setting it up from its
//! pinned files after the user approves them, checking it at every launch,
//! and the commands Settings uses.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use mochi_core::scene::possible_tags;
use mochi_core::vision::{EmbedRequest, EmbedResult, VisionEmbedder, VisionWorkerFailure};
use mochi_db::{DatabaseWriter, JobOrigin, SceneInstallation};
use mochi_inference::artifacts::{
    ArtifactKind, InstalledFile, RuntimeTarget, SCENE_CATALOG, install_scene_runtime,
    scene_catalog_for, scene_runtime_library_file, verify_installed,
};
use mochi_inference::{DownloadError, Downloader, PinnedArtifact, Stage};
use mochi_platform::path_key;
use tauri::{AppHandle, Emitter, State};

use crate::ai_commands::{self, write};
use crate::ipc::{AiDownloadStatusDto, DownloadPlanDto, ScenePackDto};
use crate::shell::{AppState, CommandResult, read};
use crate::vision::{ProcessVisionEmbedder, SCENE_MODEL, vision_threads, vision_worker_path};

const PROGRESS_EVENT: &str = "scene-pack-progress";
/// Progress events are sent at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// The first request waits for the worker to load the model.
const WORKER_TIMEOUT: Duration = Duration::from_secs(120);
/// Per image on a 2016 server CPU with 4 threads (ADR 0029); an upper
/// estimate for most computers.
const SECONDS_PER_IMAGE_AT_FOUR_THREADS: f64 = 0.25;
/// The self-test photo (CC0, `skimage.data.chelsea`) and its embedding from
/// open_clip, the model the cutoffs were measured with.
const SMOKE_IMAGE: &[u8] = include_bytes!("../../mochi-vision-worker/tests/fixtures/chelsea.webp");
const SMOKE_REFERENCE: &str =
    include_str!("../../mochi-vision-worker/tests/fixtures/reference.json");
const MIN_SMOKE_COSINE: f64 = 0.999;

/// The embedder the `vision_embedding` jobs use. Empty until the scene pack
/// is set up and has passed its self-test. While empty it reports the worker
/// as unavailable, which jobs retry with backoff: at launch the check takes a
/// moment, and a job claimed meanwhile must not fail for good.
#[derive(Default)]
pub struct SceneEmbedder {
    current: RwLock<Option<Arc<ProcessVisionEmbedder>>>,
}

impl SceneEmbedder {
    fn set(&self, embedder: Option<Arc<ProcessVisionEmbedder>>) {
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = embedder;
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl VisionEmbedder for SceneEmbedder {
    fn embed(&self, request: &EmbedRequest) -> Result<EmbedResult, VisionWorkerFailure> {
        let current = self
            .current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match current {
            Some(embedder) => embedder.embed(request),
            None => Err(VisionWorkerFailure::Unavailable),
        }
    }
}

/// The scene pack's files, worker, and setup progress.
pub struct ScenePack {
    embedder: Arc<SceneEmbedder>,
    cancel: AtomicBool,
    status: Mutex<Option<AiDownloadStatusDto>>,
    /// Why the last check of the installed pack failed, for Settings.
    problem: Mutex<Option<String>>,
    /// The ONNX Runtime library the running worker uses; the animal pack
    /// runs on it too.
    library: Mutex<Option<PathBuf>>,
    models_dir: PathBuf,
    cache_root: PathBuf,
}

impl ScenePack {
    #[must_use]
    pub fn new(models_dir: PathBuf, cache_root: PathBuf) -> Self {
        Self {
            embedder: Arc::new(SceneEmbedder::default()),
            cancel: AtomicBool::new(false),
            status: Mutex::new(None),
            problem: Mutex::new(None),
            library: Mutex::new(None),
            models_dir,
            cache_root,
        }
    }

    #[must_use]
    pub fn embedder(&self) -> Arc<SceneEmbedder> {
        self.embedder.clone()
    }

    fn status(&self) -> Option<AiDownloadStatusDto> {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_status(&self, status: AiDownloadStatusDto) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Some(status);
    }

    fn problem(&self) -> Option<String> {
        self.problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Check a recorded installation's files and start its worker. Called
    /// at launch, off the async threads.
    pub fn activate(&self, installation: &SceneInstallation) -> Result<(), String> {
        let result = self
            .check(installation)
            .and_then(|(library, model)| self.start(&library, &model));
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = result.clone().err();
        result
    }

    fn check(&self, installation: &SceneInstallation) -> Result<(PathBuf, PathBuf), String> {
        let runtime_dir = relative(&self.cache_root, &installation.runtime_dir);
        let files: Vec<InstalledFile> = installation
            .runtime_files
            .iter()
            .map(|(relative_path, sha256)| InstalledFile {
                relative_path: relative_path.clone(),
                sha256: sha256.clone(),
            })
            .collect();
        verify_installed(&runtime_dir, &files, &AtomicBool::new(false)).map_err(|_| {
            "The scene pack's runtime is missing or changed. Set it up again.".to_owned()
        })?;
        let pinned = SCENE_CATALOG
            .iter()
            .find(|artifact| artifact.id == installation.model_artifact)
            .ok_or_else(|| "This version of Mochi uses a different scene model.".to_owned())?;
        let model = self.models_dir.join(&installation.model_file);
        // The model was verified by hash when it was set up; the size check
        // and the self-test catch a missing or replaced file at launch.
        if fs::metadata(&model).map(|metadata| metadata.len()).ok() != Some(pinned.byte_length) {
            return Err("The scene model is missing or changed. Set it up again.".to_owned());
        }
        Ok((runtime_dir.join(&installation.library), model))
    }

    /// Bytes the installed model and runtime files take on disk.
    fn disk_bytes(&self, installation: &SceneInstallation) -> u64 {
        let size = |path: PathBuf| fs::metadata(path).map_or(0, |metadata| metadata.len());
        let runtime_dir = relative(&self.cache_root, &installation.runtime_dir);
        size(self.models_dir.join(&installation.model_file))
            + installation
                .runtime_files
                .iter()
                .map(|(file, _)| size(relative(&runtime_dir, file)))
                .sum::<u64>()
    }

    /// Start a worker on `library` and `model` and keep it only when it
    /// passes the self-test.
    pub fn start(&self, library: &Path, model: &Path) -> Result<(), String> {
        let embedder = Arc::new(ProcessVisionEmbedder::new(
            &vision_worker_path(),
            library,
            model,
            vision_threads(),
            WORKER_TIMEOUT,
        ));
        self_test(embedder.as_ref(), &self.cache_root)?;
        self.embedder.set(Some(embedder));
        *self.library.lock().unwrap_or_else(PoisonError::into_inner) = Some(library.to_owned());
        Ok(())
    }

    /// The ONNX Runtime library of the running, self-tested worker.
    #[must_use]
    pub fn runtime_library(&self) -> Option<PathBuf> {
        if !self.embedder.is_active() {
            return None;
        }
        self.library
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// `/`-separated `path` under `root`.
fn relative(root: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(root.to_path_buf(), |path, segment| path.join(segment))
}

fn smoke_reference() -> Vec<f64> {
    let reference: serde_json::Value =
        serde_json::from_str(SMOKE_REFERENCE).expect("the bundled reference is valid JSON");
    reference["embeddings"]["chelsea"]
        .as_array()
        .expect("the bundled reference holds the self-test photo")
        .iter()
        .filter_map(serde_json::Value::as_f64)
        .collect()
}

/// Embed the bundled photo and compare it with its known embedding: proves
/// the runtime, the model, and the preprocessing agree on this computer.
fn self_test(embedder: &dyn VisionEmbedder, scratch: &Path) -> Result<(), String> {
    let failed = || "The scene pack did not pass its self-test.".to_owned();
    fs::create_dir_all(scratch).map_err(|_| failed())?;
    let photo = scratch.join(format!(
        ".scene-self-test-{}.webp",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&photo, SMOKE_IMAGE).map_err(|_| failed())?;
    let answer = embedder.embed(&EmbedRequest {
        id: 0,
        preview: path_key(&photo),
    });
    let _ = fs::remove_file(&photo);
    match answer {
        Ok(EmbedResult::Embedded(vector)) => {
            let reference = smoke_reference();
            let cosine: f64 = vector
                .iter()
                .zip(&reference)
                .map(|(a, b)| f64::from(*a) * b)
                .sum();
            if vector.len() == reference.len() && cosine >= MIN_SMOKE_COSINE {
                Ok(())
            } else {
                tracing::warn!(cosine, "scene pack self-test mismatch");
                Err(failed())
            }
        }
        Ok(EmbedResult::Failed(failure)) => Err(failure.message),
        Err(failure) => Err(failure.to_string()),
    }
}

/// The files Settings offers to download: every scene file for this
/// computer until the pack is set up. Files already downloaded and verified
/// are reused, not fetched again.
async fn plan(
    state: &State<'_, AppState>,
) -> CommandResult<(
    Vec<&'static PinnedArtifact>,
    DownloadPlanDto,
    Option<RuntimeTarget>,
)> {
    let capabilities = ai_commands::capabilities(state).await?;
    let target = ai_commands::runtime_target(&capabilities);
    let installed = read(state, |reader| reader.scene_pack_installation()).await?;
    let needed: Vec<_> = if target.is_none() || installed.is_some() {
        Vec::new()
    } else {
        scene_catalog_for(target).collect()
    };
    let note = target
        .is_none()
        .then(|| "The scene pack is not available for this system yet.".to_owned());
    let dto = crate::ai_downloads::plan_dto(&needed, note.as_deref(), &state.ai_paths.models_dir);
    Ok((needed, dto, target))
}

/// The scene pack as Settings shows it.
#[tauri::command]
pub async fn get_scene_pack(state: State<'_, AppState>) -> CommandResult<ScenePackDto> {
    let capabilities = ai_commands::capabilities(&state).await?;
    let available = ai_commands::runtime_target(&capabilities).is_some();
    let (installation, enabled, counts, updating) = read(&state, |reader| {
        Ok((
            reader.scene_pack_installation()?,
            reader.scene_pack_enabled()?,
            reader.scene_counts(SCENE_MODEL)?,
            reader.projection_backlog()?,
        ))
    })
    .await?;
    let disk_bytes = installation
        .as_ref()
        .map_or(0, |installation| state.scene.disk_bytes(installation));
    // `vision_threads` is already between one and four.
    let threads = vision_threads() as f64;
    let estimate = counts.missing as f64 * SECONDS_PER_IMAGE_AT_FOUR_THREADS * 4.0 / threads;
    Ok(ScenePackDto {
        available,
        installed: installation.is_some(),
        active: state.scene.embedder.is_active(),
        enabled,
        problem: state.scene.problem(),
        tags: possible_tags().into_iter().map(str::to_owned).collect(),
        embedded: counts.embedded,
        pending: counts.pending,
        missing: counts.missing,
        estimated_seconds: estimate.ceil() as u64,
        updating,
        disk_bytes,
    })
}

#[tauri::command]
pub async fn get_scene_pack_plan(state: State<'_, AppState>) -> CommandResult<DownloadPlanDto> {
    Ok(plan(&state).await?.1)
}

#[tauri::command]
pub async fn get_scene_pack_install_status(
    state: State<'_, AppState>,
) -> CommandResult<Option<AiDownloadStatusDto>> {
    Ok(state.scene.status())
}

#[tauri::command]
pub async fn cancel_scene_pack_install(state: State<'_, AppState>) -> CommandResult<()> {
    state.scene.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

/// Download the approved scene files, verify each, install the runtime,
/// self-test, and turn the pack on. The user approved exactly
/// `artifact_ids`; anything else is refused. Existing images are not queued:
/// Settings asks first. Progress arrives as `scene-pack-progress` events.
#[tauri::command]
pub async fn start_scene_pack_install(
    app: AppHandle,
    state: State<'_, AppState>,
    artifact_ids: Vec<String>,
) -> CommandResult<()> {
    let (needed, plan, target) = plan(&state).await?;
    let Some(target) = target else {
        return Err("The scene pack is not available for this system yet.".to_owned());
    };
    if needed.is_empty() {
        return Err("The scene pack is already set up.".to_owned());
    }
    // The pack needs every file; partial approval cannot set it up.
    let approved = needed.len() == artifact_ids.len()
        && needed
            .iter()
            .all(|artifact| artifact_ids.iter().any(|id| id == artifact.id));
    if !approved {
        return Err("The download list changed; review it again.".to_owned());
    }
    if state.storage_control.running() {
        return Err("Wait for the folder move to finish first.".to_owned());
    }
    if !plan.enough_space {
        return Err("There is not enough free disk space for these downloads.".to_owned());
    }
    {
        let mut status = state
            .scene
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if status.as_ref().is_some_and(|status| status.running) {
            return Err("The scene pack is already being set up.".to_owned());
        }
        state.scene.cancel.store(false, Ordering::SeqCst);
        *status = Some(AiDownloadStatusDto {
            running: true,
            stage: "downloading".to_owned(),
            ..AiDownloadStatusDto::default()
        });
    }
    let job = InstallJob {
        app,
        scene: state.scene.clone(),
        writer: state.writer.clone(),
        target,
    };
    let spawned = std::thread::Builder::new()
        .name("scene-pack-install".to_owned())
        .spawn(move || job.run(&needed));
    if spawned.is_err() {
        state.scene.set_status(AiDownloadStatusDto::default());
        return Err("The download could not start.".to_owned());
    }
    Ok(())
}

/// Show or hide scene tags; nothing is computed (plan §6.7).
#[tauri::command]
pub async fn set_scene_pack_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> CommandResult<()> {
    write(&state, move |db| db.set_scene_pack_enabled(enabled)).await?;
    state.waker.wake();
    Ok(())
}

/// **Run on existing images**: queue every previewed image without an
/// embedding. Returns how many were queued.
#[tauri::command]
pub async fn run_scene_pack(state: State<'_, AppState>) -> CommandResult<u64> {
    if !state.scene.embedder.is_active() {
        return Err("Set up the scene pack first.".to_owned());
    }
    let queued = write(&state, |db| {
        db.queue_missing_embeddings(SCENE_MODEL, JobOrigin::User)
    })
    .await?;
    state.waker.wake();
    Ok(queued)
}

/// **Remove**: stop the worker, delete every scene result and the pack's
/// files, and re-project the affected images.
#[tauri::command]
pub async fn remove_scene_pack(state: State<'_, AppState>) -> CommandResult<()> {
    if state.scene.status().is_some_and(|status| status.running) {
        return Err("Wait for the scene pack setup to finish first.".to_owned());
    }
    let installation = read(&state, |reader| reader.scene_pack_installation()).await?;
    state.scene.embedder.set(None);
    *state
        .scene
        .library
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    // The animal pack runs on this runtime; it stops until scene tags are
    // set up again.
    crate::animal_pack::stop(&state.animals);
    *state
        .scene
        .problem
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    write(&state, |db| db.remove_scene_pack()).await?;
    if let Some(installation) = installation {
        let _ = fs::remove_dir_all(relative(
            &state.ai_paths.cache_root,
            &installation.runtime_dir,
        ));
        let _ = fs::remove_file(state.ai_paths.models_dir.join(&installation.model_file));
    }
    state.waker.wake();
    Ok(())
}

struct InstallJob {
    app: AppHandle,
    scene: Arc<ScenePack>,
    writer: DatabaseWriter,
    target: RuntimeTarget,
}

impl InstallJob {
    fn report(&self, status: AiDownloadStatusDto, last: &mut Instant, force: bool) {
        self.scene.set_status(status.clone());
        if force || last.elapsed() >= PROGRESS_INTERVAL {
            *last = Instant::now();
            let _ = self.app.emit(PROGRESS_EVENT, status);
        }
    }

    fn finish(&self, stage: &str, message: String) {
        let status = AiDownloadStatusDto {
            running: false,
            stage: stage.to_owned(),
            message: Some(message),
            ..self.scene.status().unwrap_or_default()
        };
        self.report(status, &mut Instant::now(), true);
    }

    fn run(self, files: &[&'static PinnedArtifact]) {
        match self.install(files) {
            Ok(()) => self.finish("done", "The scene pack is set up.".to_owned()),
            Err(Some(message)) => self.finish("failed", message),
            Err(None) => self.finish(
                "cancelled",
                "Setup cancelled. Finished files are kept and the rest resumes next time."
                    .to_owned(),
            ),
        }
    }

    /// `Err(None)` when cancelled.
    fn install(&self, files: &[&'static PinnedArtifact]) -> Result<(), Option<String>> {
        let Ok(downloader) = Downloader::new(concat!("Mochi/", env!("CARGO_PKG_VERSION"))) else {
            return Err(Some("The download could not start.".to_owned()));
        };
        let overall_total: u64 = files.iter().map(|artifact| artifact.byte_length).sum();
        let mut last = Instant::now() - PROGRESS_INTERVAL;
        let mut finished = 0;
        let mut fetched = Vec::new();
        for artifact in files {
            let path = downloader
                .fetch(
                    artifact,
                    &self.scene.models_dir,
                    &self.scene.cancel,
                    &mut |stage, done| {
                        let status = AiDownloadStatusDto {
                            running: true,
                            artifact_id: Some(artifact.id.to_owned()),
                            description: artifact.description.to_owned(),
                            stage: match stage {
                                Stage::Downloading => "downloading",
                                Stage::Verifying => "verifying",
                            }
                            .to_owned(),
                            done,
                            total: artifact.byte_length,
                            overall_done: finished
                                + if stage == Stage::Downloading {
                                    done
                                } else {
                                    artifact.byte_length
                                },
                            overall_total,
                            message: None,
                            result: None,
                        };
                        self.report(status, &mut last, false);
                    },
                )
                .map_err(|error| match error {
                    DownloadError::Cancelled => None,
                    DownloadError::Mismatch => Some(format!(
                        "{} did not match its expected checksum and was discarded. Try again.",
                        artifact.description
                    )),
                    DownloadError::Io(_) => Some(format!(
                        "{} could not be saved. Check free disk space and try again.",
                        artifact.description
                    )),
                    _ => Some(format!(
                        "{} could not be downloaded. Check the internet connection and try again; finished files are kept.",
                        artifact.description
                    )),
                })?;
            finished += artifact.byte_length;
            fetched.push((*artifact, path));
        }
        self.report(
            AiDownloadStatusDto {
                running: true,
                stage: "installing".to_owned(),
                description: "Setting up and testing the scene pack".to_owned(),
                overall_done: overall_total,
                overall_total,
                ..AiDownloadStatusDto::default()
            },
            &mut last,
            true,
        );
        let find = |kind: ArtifactKind| {
            fetched
                .iter()
                .find(|(artifact, _)| artifact.kind == kind)
                .ok_or_else(|| Some("A scene pack file is missing.".to_owned()))
        };
        let (model, model_path) = find(ArtifactKind::Model)?;
        let (runtime, archive) = find(ArtifactKind::Runtime)?;
        let runtime_dir = format!("runtimes/{}", runtime.id);
        let destination = relative(&self.scene.cache_root, &runtime_dir);
        // A half-finished earlier setup may have left a runtime behind.
        let _ = fs::remove_dir_all(&destination);
        let installed = install_scene_runtime(archive, self.target, &destination)
            .map_err(|_| Some("The scene pack's runtime could not be set up.".to_owned()))?;
        let _ = fs::remove_file(archive);
        let library = scene_runtime_library_file(self.target);
        self.scene
            .start(&destination.join(library), model_path)
            .map_err(Some)?;
        let installation = SceneInstallation {
            model_artifact: model.id.to_owned(),
            model_file: model.file_name.to_owned(),
            runtime_artifact: runtime.id.to_owned(),
            runtime_dir,
            library: library.to_owned(),
            runtime_files: installed
                .into_iter()
                .map(|file| (file.relative_path, file.sha256))
                .collect(),
        };
        let recorded = self.writer.call_blocking(move |db| {
            db.set_scene_pack_installation(Some(&installation))?;
            db.set_scene_pack_enabled(true)
        });
        if !matches!(recorded, Ok(Ok(()))) {
            return Err(Some("The scene pack could not be recorded.".to_owned()));
        }
        *self
            .scene
            .problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::vision::{EmbedRequest, EmbedResult, VisionEmbedder, VisionWorkerFailure};

    use super::{SceneEmbedder, self_test, smoke_reference};

    /// Answers with a fixed vector, and checks it was given a readable file.
    struct Fixed(Vec<f32>);

    impl VisionEmbedder for Fixed {
        fn embed(&self, request: &EmbedRequest) -> Result<EmbedResult, VisionWorkerFailure> {
            let path = mochi_platform::path_from_key(&request.preview).unwrap();
            assert!(std::fs::read(path).unwrap().starts_with(b"RIFF"));
            Ok(EmbedResult::Embedded(self.0.clone()))
        }
    }

    #[test]
    fn the_self_test_passes_only_the_known_embedding() {
        let scratch = tempfile::tempdir().unwrap();
        let reference: Vec<f32> = smoke_reference().iter().map(|v| *v as f32).collect();
        assert!(self_test(&Fixed(reference.clone()), scratch.path()).is_ok());
        let mut wrong = reference;
        wrong.reverse();
        assert!(self_test(&Fixed(wrong), scratch.path()).is_err());
        // The temporary photo is removed either way.
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_empty_scene_embedder_reports_the_worker_unavailable() {
        let embedder = SceneEmbedder::default();
        assert!(!embedder.is_active());
        let request = EmbedRequest {
            id: 1,
            preview: mochi_core::PathKey::from_bytes(b"\x01/nowhere".to_vec()),
        };
        // Retried by the job handler, never a permanent failure.
        assert_eq!(
            embedder.embed(&request),
            Err(VisionWorkerFailure::Unavailable)
        );
    }
}
