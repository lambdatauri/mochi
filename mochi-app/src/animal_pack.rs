//! The animal pack in the app (plan §6.7, ADR 0029): its worker supervisor
//! and `animal_detection` job handler, setting it up from its pinned files
//! after the user approves them, checking it at every launch, and the
//! commands Settings uses. It runs on the scene pack's ONNX Runtime and is
//! triggered by scene embeddings, so it needs the scene pack.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use mochi_cache::PreviewCache;
use mochi_core::vision::{
    AnimalDetector, DetectRequest, DetectResponse, DetectResult, VisionErrorKind,
    VisionWorkerFailure,
};
use mochi_db::{
    AnimalInstallation, DatabaseWriter, DbError, JobOrigin, NewAnimals, PreviewRecord,
    animal_job_from_payload,
};
use mochi_inference::artifacts::ANIMAL_CATALOG;
use mochi_inference::{DownloadError, Downloader, PinnedArtifact, Stage};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::path_key;
use tauri::{AppHandle, Emitter, State};

use crate::ai_commands::write;
use crate::analysis::retry_or_fail;
use crate::ipc::{AiDownloadStatusDto, AnimalPackDto, DownloadPlanDto};
use crate::shell::{AppState, CommandResult, read};
use crate::vision::{vision_threads, vision_worker_path};
use crate::worker_process::{Message, ProcessFailure, WorkerCommand, WorkerPool};

const PROGRESS_EVENT: &str = "animal-pack-progress";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// The first request waits for the worker to load about 0.8 GB of models;
/// later ones take a few seconds for an image with several animals.
const WORKER_TIMEOUT: Duration = Duration::from_secs(180);
/// The pack's files live in their own folder under the models folder.
const PACK_DIR: &str = "animal-pack-v1";
/// Per candidate image with 4 threads on a 2016 server CPU (ADR 0029):
/// the detector, plus about one crop for BioCLIP 2. An upper estimate.
const SECONDS_PER_IMAGE_AT_FOUR_THREADS: f64 = 1.0;
/// The self-test photo (CC0, `skimage.data.chelsea`): a cat.
const SMOKE_IMAGE: &[u8] = include_bytes!("../../mochi-vision-worker/tests/fixtures/chelsea.webp");
const SMOKE_TAG: &str = "cat";

const DETECTOR_ID: &str = "megadetector-v6-apa-rtdetr-c-onnx";
const CLASSIFIER_ID: &str = "bioclip-2-image-f16-onnx";
const NAMES_ID: &str = "animal-species-v1-names";
const VECTORS_ID: &str = "animal-species-v1-vectors";

/// Runs the detector and BioCLIP 2 in one `mochi-vision-worker` process in
/// animals mode, separate from the scene worker so either can be stopped or
/// restarted alone.
pub struct ProcessAnimalDetector {
    pool: WorkerPool,
}

/// The files one animal worker reads.
pub struct AnimalFiles {
    pub runtime: PathBuf,
    pub detector: PathBuf,
    pub classifier: PathBuf,
    pub species_names: PathBuf,
    pub species_vectors: PathBuf,
}

impl ProcessAnimalDetector {
    #[must_use]
    pub fn new(worker: &Path, files: &AnimalFiles, threads: usize, timeout: Duration) -> Self {
        let mut command = WorkerCommand::new(worker);
        let pairs: [(&str, &Path); 5] = [
            ("--runtime", &files.runtime),
            ("--detector", &files.detector),
            ("--classifier", &files.classifier),
            ("--species-names", &files.species_names),
            ("--species-vectors", &files.species_vectors),
        ];
        for (flag, path) in pairs {
            command.args.push(OsString::from(flag));
            command.args.push(path.as_os_str().to_owned());
        }
        command.args.push(OsString::from("--threads"));
        command
            .args
            .push(OsString::from(threads.max(1).to_string()));
        Self {
            pool: WorkerPool::new(command, timeout, 1, "mochi-animal-reader"),
        }
    }
}

impl AnimalDetector for ProcessAnimalDetector {
    fn detect(&self, request: &DetectRequest) -> Result<DetectResult, VisionWorkerFailure> {
        self.pool
            .run::<_, DetectResponse>(request)
            .map(|response| response.result)
            .map_err(|failure| match failure {
                ProcessFailure::TimedOut => VisionWorkerFailure::TimedOut,
                ProcessFailure::Crashed => VisionWorkerFailure::Crashed,
                ProcessFailure::Unavailable => VisionWorkerFailure::Unavailable,
                ProcessFailure::Protocol => VisionWorkerFailure::Protocol,
            })
    }
}

impl Message for DetectRequest {
    fn id(&self) -> u64 {
        self.id
    }
}

impl Message for DetectResponse {
    fn id(&self) -> u64 {
        self.id
    }
}

/// The detector the `animal_detection` jobs use. Empty until the pack is set
/// up and has passed its self-test; meanwhile jobs retry with backoff.
#[derive(Default)]
pub struct AnimalHandle {
    current: RwLock<Option<Arc<dyn AnimalDetector>>>,
}

impl AnimalHandle {
    fn set(&self, detector: Option<Arc<dyn AnimalDetector>>) {
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = detector;
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl AnimalDetector for AnimalHandle {
    fn detect(&self, request: &DetectRequest) -> Result<DetectResult, VisionWorkerFailure> {
        let current = self
            .current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match current {
            Some(detector) => detector.detect(request),
            None => Err(VisionWorkerFailure::Unavailable),
        }
    }
}

/// Finds and names the animals in one asset's cached preview and stores
/// them. Idempotent: an asset with a stored result completes at once.
pub struct AnimalJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    detector: Arc<dyn AnimalDetector>,
    next_request: AtomicU64,
}

impl AnimalJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        detector: Arc<dyn AnimalDetector>,
    ) -> Self {
        Self {
            writer,
            cache,
            detector,
            next_request: AtomicU64::new(1),
        }
    }
}

impl JobHandler for AnimalJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(asset_id) = animal_job_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid animal job".to_owned());
        };
        let prepared = self.writer.call_blocking(move |db| {
            Ok::<_, DbError>((db.has_animals(asset_id)?, db.preview(asset_id)?))
        });
        let (done, preview) = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(DbError::UnknownAsset)) => return JobOutcome::Completed,
            _ => return JobOutcome::Retry("could not read the asset".to_owned()),
        };
        if done {
            return JobOutcome::Completed;
        }
        let Some(PreviewRecord::Ready { preview, .. }) = preview else {
            return retry_or_fail(context, "the image has no preview yet");
        };
        if !self.cache.verify(&preview.path, &preview.image) {
            return retry_or_fail(context, "the cached preview is missing or changed");
        }
        let request = DetectRequest {
            id: self.next_request.fetch_add(1, Ordering::Relaxed),
            preview: path_key(&self.cache.resolve(&preview.path)),
        };
        if context.is_cancelled() {
            return JobOutcome::Interrupted;
        }
        let started = Instant::now();
        let detections = match self.detector.detect(&request) {
            Ok(DetectResult::Detected(detections)) => detections,
            Ok(DetectResult::Failed(failure)) => {
                return match failure.kind {
                    VisionErrorKind::RuntimeUnavailable | VisionErrorKind::InvalidRequest => {
                        JobOutcome::Failed(failure.message)
                    }
                    VisionErrorKind::Io
                    | VisionErrorKind::UnreadableImage
                    | VisionErrorKind::Inference => retry_or_fail(context, &failure.message),
                };
            }
            Err(failure) => {
                tracing::warn!(%failure, "animal detection failed");
                return retry_or_fail(context, &failure.to_string());
            }
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let sha256 = preview.image.sha256;
        let stored = self.writer.call_blocking(move |db| {
            db.record_animals(
                asset_id,
                &NewAnimals {
                    detections: &detections,
                    preview_sha256: Some(&sha256),
                    duration_ms,
                },
            )
        });
        match stored {
            Ok(Ok(())) | Ok(Err(DbError::UnknownAsset)) => JobOutcome::Completed,
            _ => JobOutcome::Retry("could not store the animals".to_owned()),
        }
    }
}

/// The animal pack's files, worker, and setup progress.
pub struct AnimalPack {
    handle: Arc<AnimalHandle>,
    cancel: AtomicBool,
    status: Mutex<Option<AiDownloadStatusDto>>,
    problem: Mutex<Option<String>>,
    models_dir: PathBuf,
    cache_root: PathBuf,
}

impl AnimalPack {
    #[must_use]
    pub fn new(models_dir: PathBuf, cache_root: PathBuf) -> Self {
        Self {
            handle: Arc::new(AnimalHandle::default()),
            cancel: AtomicBool::new(false),
            status: Mutex::new(None),
            problem: Mutex::new(None),
            models_dir,
            cache_root,
        }
    }

    #[must_use]
    pub fn detector(&self) -> Arc<AnimalHandle> {
        self.handle.clone()
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.handle.is_active()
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

    fn set_problem(&self, problem: Option<String>) {
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = problem;
    }

    /// Check a recorded installation's files and start its worker on the
    /// scene pack's runtime `library`. Called at launch, off the async
    /// threads.
    pub fn activate(
        &self,
        installation: &AnimalInstallation,
        library: &Path,
    ) -> Result<(), String> {
        let result = self.check(installation).and_then(|files| {
            self.start(&AnimalFiles {
                runtime: library.to_owned(),
                ..files
            })
        });
        self.set_problem(result.clone().err());
        result
    }

    /// The installed files, each the size its pinned artifact says. They
    /// were verified by hash when set up; the size check and the self-test
    /// catch a missing or replaced file at launch.
    fn check(&self, installation: &AnimalInstallation) -> Result<AnimalFiles, String> {
        let file = |id: &str, relative_path: &str| -> Result<PathBuf, String> {
            let pinned = pinned(id).ok_or_else(|| {
                "This version of Mochi uses different animal pack files.".to_owned()
            })?;
            let path = relative(&self.models_dir, relative_path);
            if fs::metadata(&path).map(|metadata| metadata.len()).ok() != Some(pinned.byte_length) {
                return Err(
                    "The animal pack's files are missing or changed. Set it up again.".to_owned(),
                );
            }
            Ok(path)
        };
        Ok(AnimalFiles {
            runtime: PathBuf::new(),
            detector: file(DETECTOR_ID, &installation.detector)?,
            classifier: file(CLASSIFIER_ID, &installation.classifier)?,
            species_names: file(NAMES_ID, &installation.species_names)?,
            species_vectors: file(VECTORS_ID, &installation.species_vectors)?,
        })
    }

    fn disk_bytes(&self, installation: &AnimalInstallation) -> u64 {
        [
            &installation.detector,
            &installation.classifier,
            &installation.species_names,
            &installation.species_vectors,
        ]
        .into_iter()
        .map(|file| fs::metadata(relative(&self.models_dir, file)).map_or(0, |m| m.len()))
        .sum()
    }

    /// Start a worker and keep it only when it passes the self-test.
    pub fn start(&self, files: &AnimalFiles) -> Result<(), String> {
        let detector = Arc::new(ProcessAnimalDetector::new(
            &vision_worker_path(),
            files,
            vision_threads(),
            WORKER_TIMEOUT,
        ));
        self_test(detector.as_ref(), &self.cache_root)?;
        self.handle.set(Some(detector));
        Ok(())
    }

    fn stop(&self) {
        self.handle.set(None);
    }
}

fn pinned(id: &str) -> Option<&'static PinnedArtifact> {
    ANIMAL_CATALOG.iter().find(|artifact| artifact.id == id)
}

/// `/`-separated `path` under `root`.
fn relative(root: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(root.to_path_buf(), |path, segment| path.join(segment))
}

/// Detect the bundled cat photo: proves the runtime, the models, the table,
/// and the preprocessing work together on this computer.
fn self_test(detector: &dyn AnimalDetector, scratch: &Path) -> Result<(), String> {
    let failed = || "The animal pack did not pass its self-test.".to_owned();
    fs::create_dir_all(scratch).map_err(|_| failed())?;
    let photo = scratch.join(format!(
        ".animal-self-test-{}.webp",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&photo, SMOKE_IMAGE).map_err(|_| failed())?;
    let answer = detector.detect(&DetectRequest {
        id: 0,
        preview: path_key(&photo),
    });
    let _ = fs::remove_file(&photo);
    match answer {
        Ok(DetectResult::Detected(detections))
            if detections
                .iter()
                .any(|detection| detection.tags.iter().any(|tag| tag == SMOKE_TAG)) =>
        {
            Ok(())
        }
        Ok(DetectResult::Detected(detections)) => {
            tracing::warn!(found = detections.len(), "animal pack self-test mismatch");
            Err(failed())
        }
        Ok(DetectResult::Failed(failure)) => Err(failure.message),
        Err(failure) => Err(failure.to_string()),
    }
}

/// The files Settings offers to download: the whole pack until it is set
/// up, and nothing while the scene pack, whose runtime it uses, is missing.
async fn plan(
    state: &State<'_, AppState>,
) -> CommandResult<(Vec<&'static PinnedArtifact>, DownloadPlanDto)> {
    let (scene, installed) = read(state, |reader| {
        Ok((
            reader.scene_pack_installation()?,
            reader.animal_pack_installation()?,
        ))
    })
    .await?;
    let note = scene
        .is_none()
        .then(|| "Set up scene tags first; the animal pack builds on them.".to_owned());
    let needed: Vec<_> = if scene.is_none() || installed.is_some() {
        Vec::new()
    } else {
        ANIMAL_CATALOG.iter().collect()
    };
    let dto = crate::ai_downloads::plan_dto(&needed, note.as_deref(), &state.ai_paths.models_dir);
    Ok((needed, dto))
}

/// The animal pack as Settings shows it.
#[tauri::command]
pub async fn get_animal_pack(state: State<'_, AppState>) -> CommandResult<AnimalPackDto> {
    let (scene, installation, enabled, counts, updating) = read(&state, |reader| {
        Ok((
            reader.scene_pack_installation()?,
            reader.animal_pack_installation()?,
            reader.animal_pack_enabled()?,
            reader.animal_counts()?,
            reader.projection_backlog()?,
        ))
    })
    .await?;
    let disk_bytes = installation
        .as_ref()
        .map_or(0, |installation| state.animals.disk_bytes(installation));
    // `vision_threads` is already between one and four.
    let threads = vision_threads() as f64;
    let estimate = counts.missing as f64 * SECONDS_PER_IMAGE_AT_FOUR_THREADS * 4.0 / threads;
    Ok(AnimalPackDto {
        scene_ready: scene.is_some(),
        installed: installation.is_some(),
        active: state.animals.is_active(),
        enabled,
        problem: state.animals.problem(),
        download_bytes: ANIMAL_CATALOG
            .iter()
            .map(|artifact| artifact.byte_length)
            .sum(),
        detected: counts.detected,
        with_animals: counts.with_animals,
        pending: counts.pending,
        missing: counts.missing,
        unknown: counts.unknown,
        estimated_seconds: estimate.ceil() as u64,
        updating,
        disk_bytes,
    })
}

#[tauri::command]
pub async fn get_animal_pack_plan(state: State<'_, AppState>) -> CommandResult<DownloadPlanDto> {
    Ok(plan(&state).await?.1)
}

#[tauri::command]
pub async fn get_animal_pack_install_status(
    state: State<'_, AppState>,
) -> CommandResult<Option<AiDownloadStatusDto>> {
    Ok(state.animals.status())
}

#[tauri::command]
pub async fn cancel_animal_pack_install(state: State<'_, AppState>) -> CommandResult<()> {
    state.animals.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

/// Download the approved files, verify each, self-test on the scene pack's
/// runtime, and turn the pack on. The user approved exactly `artifact_ids`.
/// Existing images are not queued: Settings asks first. Progress arrives as
/// `animal-pack-progress` events.
#[tauri::command]
pub async fn start_animal_pack_install(
    app: AppHandle,
    state: State<'_, AppState>,
    artifact_ids: Vec<String>,
) -> CommandResult<()> {
    let (needed, plan) = plan(&state).await?;
    if needed.is_empty() {
        return Err(plan
            .note
            .unwrap_or_else(|| "The animal pack is already set up.".to_owned()));
    }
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
    let library = state
        .scene
        .runtime_library()
        .ok_or_else(|| "Scene tags must be working before the animal pack is set up.".to_owned())?;
    {
        let mut status = state
            .animals
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if status.as_ref().is_some_and(|status| status.running) {
            return Err("The animal pack is already being set up.".to_owned());
        }
        state.animals.cancel.store(false, Ordering::SeqCst);
        *status = Some(AiDownloadStatusDto {
            running: true,
            stage: "downloading".to_owned(),
            ..AiDownloadStatusDto::default()
        });
    }
    let job = InstallJob {
        app,
        pack: state.animals.clone(),
        writer: state.writer.clone(),
        library,
    };
    let spawned = std::thread::Builder::new()
        .name("animal-pack-install".to_owned())
        .spawn(move || job.run(&needed));
    if spawned.is_err() {
        state.animals.set_status(AiDownloadStatusDto::default());
        return Err("The download could not start.".to_owned());
    }
    Ok(())
}

/// Show or hide animal tags; nothing is computed.
#[tauri::command]
pub async fn set_animal_pack_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> CommandResult<()> {
    write(&state, move |db| db.set_animal_pack_enabled(enabled)).await?;
    state.waker.wake();
    Ok(())
}

/// **Run on existing images**: queue every candidate image without a
/// result. Returns how many were queued.
#[tauri::command]
pub async fn run_animal_pack(state: State<'_, AppState>) -> CommandResult<u64> {
    if !state.animals.is_active() {
        return Err("Set up the animal pack first.".to_owned());
    }
    let queued = write(&state, |db| db.queue_missing_animals(JobOrigin::User)).await?;
    state.waker.wake();
    Ok(queued)
}

/// **Remove**: stop the worker, delete every animal result and the pack's
/// files, and re-project the affected images.
#[tauri::command]
pub async fn remove_animal_pack(state: State<'_, AppState>) -> CommandResult<()> {
    if state.animals.status().is_some_and(|status| status.running) {
        return Err("Wait for the animal pack setup to finish first.".to_owned());
    }
    state.animals.stop();
    state.animals.set_problem(None);
    write(&state, |db| db.remove_animal_pack()).await?;
    let _ = fs::remove_dir_all(state.ai_paths.models_dir.join(PACK_DIR));
    state.waker.wake();
    Ok(())
}

/// Stop the animal worker, for example when the scene pack it runs on is
/// removed.
pub(crate) fn stop(pack: &AnimalPack) {
    pack.stop();
    pack.set_problem(Some(
        "Set up scene tags again to use the animal pack.".to_owned(),
    ));
}

struct InstallJob {
    app: AppHandle,
    pack: Arc<AnimalPack>,
    writer: DatabaseWriter,
    library: PathBuf,
}

impl InstallJob {
    fn report(&self, status: AiDownloadStatusDto, last: &mut Instant, force: bool) {
        self.pack.set_status(status.clone());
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
            ..self.pack.status().unwrap_or_default()
        };
        self.report(status, &mut Instant::now(), true);
    }

    fn run(self, files: &[&'static PinnedArtifact]) {
        match self.install(files) {
            Ok(()) => self.finish("done", "The animal pack is set up.".to_owned()),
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
        let folder = self.pack.models_dir.join(PACK_DIR);
        let overall_total: u64 = files.iter().map(|artifact| artifact.byte_length).sum();
        let mut last = Instant::now() - PROGRESS_INTERVAL;
        let mut finished = 0;
        for artifact in files {
            downloader
                .fetch(artifact, &folder, &self.pack.cancel, &mut |stage, done| {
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
                })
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
        }
        self.report(
            AiDownloadStatusDto {
                running: true,
                stage: "installing".to_owned(),
                description: "Testing the animal pack".to_owned(),
                overall_done: overall_total,
                overall_total,
                ..AiDownloadStatusDto::default()
            },
            &mut last,
            true,
        );
        let installed = |id: &str| {
            pinned(id).map_or_else(String::new, |artifact| {
                format!("{PACK_DIR}/{}", artifact.file_name)
            })
        };
        let installation = AnimalInstallation {
            detector: installed(DETECTOR_ID),
            classifier: installed(CLASSIFIER_ID),
            species_names: installed(NAMES_ID),
            species_vectors: installed(VECTORS_ID),
        };
        let files = self.pack.check(&installation).map_err(Some)?;
        self.pack
            .start(&AnimalFiles {
                runtime: self.library.clone(),
                ..files
            })
            .map_err(Some)?;
        let recorded = self.writer.call_blocking(move |db| {
            db.set_animal_pack_installation(Some(&installation))?;
            db.set_animal_pack_enabled(true)
        });
        if !matches!(recorded, Ok(Ok(()))) {
            return Err(Some("The animal pack could not be recorded.".to_owned()));
        }
        self.pack.set_problem(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::vision::{
        AnimalDetection, AnimalDetector, DetectRequest, DetectResult, VisionWorkerFailure,
    };

    use super::{
        ANIMAL_CATALOG, AnimalHandle, CLASSIFIER_ID, DETECTOR_ID, NAMES_ID, VECTORS_ID, pinned,
        self_test,
    };

    /// Answers with fixed tags, and checks it was given a readable file.
    struct Fixed(Vec<&'static str>);

    impl AnimalDetector for Fixed {
        fn detect(&self, request: &DetectRequest) -> Result<DetectResult, VisionWorkerFailure> {
            let path = mochi_platform::path_from_key(&request.preview).unwrap();
            assert!(std::fs::read(path).unwrap().starts_with(b"RIFF"));
            Ok(DetectResult::Detected(vec![AnimalDetection {
                bbox: [0.0, 0.0, 1.0, 1.0],
                confidence: 0.9,
                species: Vec::new(),
                tags: self.0.iter().map(|tag| (*tag).to_owned()).collect(),
            }]))
        }
    }

    #[test]
    fn the_self_test_needs_the_cat() {
        let scratch = tempfile::tempdir().unwrap();
        assert!(self_test(&Fixed(vec!["cat", "mammal"]), scratch.path()).is_ok());
        assert!(self_test(&Fixed(vec!["dog"]), scratch.path()).is_err());
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_empty_handle_reports_the_worker_unavailable() {
        let handle = AnimalHandle::default();
        assert!(!handle.is_active());
        let request = DetectRequest {
            id: 1,
            preview: mochi_core::PathKey::from_bytes(b"\x01/nowhere".to_vec()),
        };
        assert_eq!(
            handle.detect(&request),
            Err(VisionWorkerFailure::Unavailable)
        );
    }

    #[test]
    fn every_pack_file_is_pinned() {
        for id in [DETECTOR_ID, CLASSIFIER_ID, NAMES_ID, VECTORS_ID] {
            assert!(pinned(id).is_some(), "{id}");
        }
        assert_eq!(ANIMAL_CATALOG.len(), 4);
    }
}
