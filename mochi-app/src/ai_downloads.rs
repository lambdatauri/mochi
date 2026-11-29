//! Let Mochi download and set up the pinned model and runtimes itself
//! (plan §6.3). Only pinned files are fetched, only after the user approves
//! the listed downloads, after a free-space check, and each file is
//! verified by SHA-256 before it is set up.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mochi_db::{BackendPreference, DatabaseWriter, SettingsPatch};
use mochi_inference::artifacts::ArtifactKind;
use mochi_inference::{
    Backend, DEFAULT_MODEL_PROFILE_ID, DownloadError, Downloader, InferenceService, ModelPin,
    PinnedArtifact, Stage, catalog_for, model_pin,
};
use mochi_platform::{NvidiaProbe, PlatformCapabilities};
use tauri::{AppHandle, Emitter, State};

use crate::ai_commands::{self, set_up_from_folder};
use crate::analysis::RuntimeMonitor;
use crate::ipc::{AiDownloadStatusDto, DownloadItemDto, DownloadPlanDto};
use crate::shell::{AppState, CommandResult, read};

const PROGRESS_EVENT: &str = "ai-download-progress";
/// Progress events are sent at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// Extracted runtimes take up to about two and a half times their archive
/// size (the Linux CPU build: 17 MB packed, 43 MB installed).
const EXTRACTION_FACTOR: u64 = 3;

/// The one download that may run at a time, and its last reported state.
#[derive(Default)]
pub struct DownloadControl {
    cancel: AtomicBool,
    status: Mutex<Option<AiDownloadStatusDto>>,
}

impl DownloadControl {
    fn status(&self) -> Option<AiDownloadStatusDto> {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, status: AiDownloadStatusDto) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Some(status);
    }

    /// Whether a download is running, so a folder move waits for it.
    pub(crate) fn running(&self) -> bool {
        self.status().is_some_and(|status| status.running)
    }

    /// Claim the slot; false when a download is already running.
    fn begin(&self) -> bool {
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        if status.as_ref().is_some_and(|status| status.running) {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        *status = Some(AiDownloadStatusDto {
            running: true,
            stage: "downloading".to_owned(),
            ..AiDownloadStatusDto::default()
        });
        true
    }
}

fn host(url: &str) -> String {
    url.trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn purpose(artifact: &PinnedArtifact) -> &'static str {
    match artifact.backend {
        None => "model",
        Some(Backend::Cpu) => "cpu",
        Some(Backend::Cuda) => "cuda",
    }
}

/// Which pinned files this machine still needs: `model`'s files when it is
/// to be set up, and runtimes built for its platform, with CUDA only when an
/// NVIDIA GPU was detected and the system libraries that runtime loads are
/// present (ADR 0018).
pub(crate) fn needed_artifacts(
    capabilities: &PlatformCapabilities,
    model: Option<&ModelPin>,
    installed: &[Backend],
    missing_cuda_libraries: &[String],
) -> (Vec<&'static PinnedArtifact>, Option<String>) {
    let target = ai_commands::runtime_target(capabilities);
    let nvidia = matches!(&capabilities.nvidia, NvidiaProbe::Detected { gpus } if !gpus.is_empty());
    let cuda_usable = nvidia && missing_cuda_libraries.is_empty();
    let needed = catalog_for(target)
        .filter(|artifact| match (artifact.kind, artifact.backend) {
            (ArtifactKind::Model | ArtifactKind::Projector, _) => {
                model.is_some_and(|model| model.owns(artifact))
            }
            (_, Some(Backend::Cpu)) => !installed.contains(&Backend::Cpu),
            (_, Some(Backend::Cuda)) => cuda_usable && !installed.contains(&Backend::Cuda),
            (_, None) => false,
        })
        .collect();
    let note = if target.is_none() {
        Some(
            "AI runtimes are not available for this system yet; the model can still be set up."
                .to_owned(),
        )
    } else if nvidia && !missing_cuda_libraries.is_empty() {
        Some(ai_commands::cuda_toolkit_reason(missing_cuda_libraries))
    } else {
        None
    };
    (needed, note)
}

pub(crate) fn plan_dto(
    needed: &[&'static PinnedArtifact],
    note: Option<&str>,
    destination: &Path,
) -> DownloadPlanDto {
    let total_bytes: u64 = needed.iter().map(|artifact| artifact.byte_length).sum();
    let extraction: u64 = needed
        .iter()
        .filter(|artifact| matches!(artifact.kind, ArtifactKind::Runtime | ArtifactKind::Support))
        .map(|artifact| artifact.byte_length * EXTRACTION_FACTOR)
        .sum();
    // Keep a margin so the disk is not filled to the last byte.
    let required_bytes = (total_bytes + extraction) / 20 * 21;
    let free_bytes = mochi_platform::available_space(destination);
    DownloadPlanDto {
        items: needed
            .iter()
            .map(|artifact| DownloadItemDto {
                artifact_id: artifact.id.to_owned(),
                file_name: artifact.file_name.to_owned(),
                description: artifact.description.to_owned(),
                size_bytes: artifact.byte_length,
                source: host(artifact.url),
                purpose: purpose(artifact).to_owned(),
            })
            .collect(),
        total_bytes,
        required_bytes,
        free_bytes,
        enough_space: free_bytes.is_none_or(|free| free >= required_bytes),
        destination: destination.display().to_string(),
        note: note.map(str::to_owned),
    }
}

/// The model a download sets up: the one asked for unless it is already set
/// up, otherwise the default model while no pinned model is set up.
fn model_to_download(
    requested: Option<&str>,
    set_up: &[&str],
) -> CommandResult<Option<&'static ModelPin>> {
    let pin = match requested {
        Some(id) => model_pin(id).ok_or_else(|| "This model is not available.".to_owned())?,
        None if set_up.iter().any(|id| model_pin(id).is_some()) => return Ok(None),
        None => model_pin(DEFAULT_MODEL_PROFILE_ID)
            .ok_or_else(|| "No default model is pinned.".to_owned())?,
    };
    Ok((!set_up.contains(&pin.profile_id)).then_some(pin))
}

async fn plan(
    state: &State<'_, AppState>,
    profile_id: Option<&str>,
) -> CommandResult<(
    Vec<&'static PinnedArtifact>,
    DownloadPlanDto,
    Option<&'static ModelPin>,
)> {
    let capabilities = ai_commands::capabilities(state).await?;
    let (profiles, runtimes) = read(state, |reader| {
        Ok((reader.model_profiles()?, reader.installed_runtimes()?))
    })
    .await?;
    let set_up: Vec<&str> = profiles.iter().map(|profile| profile.id.as_str()).collect();
    let model = model_to_download(profile_id, &set_up)?;
    let installed: Vec<Backend> = runtimes
        .iter()
        .filter_map(|runtime| Backend::parse(&runtime.backend))
        .collect();
    let missing = ai_commands::missing_cuda_libraries(&capabilities).await;
    let (needed, note) = needed_artifacts(&capabilities, model, &installed, &missing);
    let dto = plan_dto(&needed, note.as_deref(), &state.ai_paths.models_dir);
    Ok((needed, dto, model))
}

/// What Mochi would download, how much space it needs, and where it goes.
/// `profile_id` names a model to set up; without it, the default model is
/// included until a model is set up.
#[tauri::command]
pub async fn get_download_plan(
    state: State<'_, AppState>,
    profile_id: Option<String>,
) -> CommandResult<DownloadPlanDto> {
    Ok(plan(&state, profile_id.as_deref()).await?.1)
}

#[tauri::command]
pub async fn get_download_status(
    state: State<'_, AppState>,
) -> CommandResult<Option<AiDownloadStatusDto>> {
    Ok(state.downloads.status())
}

#[tauri::command]
pub async fn cancel_ai_download(state: State<'_, AppState>) -> CommandResult<()> {
    state.downloads.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

/// Download the approved files, verify each, and set them up. The user
/// approved exactly `artifact_ids`; anything not in the current plan is
/// refused. Progress arrives as `ai-download-progress` events.
#[tauri::command]
pub async fn start_ai_download(
    app: AppHandle,
    state: State<'_, AppState>,
    artifact_ids: Vec<String>,
    profile_id: Option<String>,
) -> CommandResult<()> {
    let (needed, plan, model) = plan(&state, profile_id.as_deref()).await?;
    let approved: Vec<&'static PinnedArtifact> = needed
        .into_iter()
        .filter(|artifact| artifact_ids.iter().any(|id| id == artifact.id))
        .collect();
    if approved.len() != artifact_ids.len() {
        return Err("The download list changed; review it again.".to_owned());
    }
    if state.storage_control.running() {
        return Err("Wait for the folder move to finish first.".to_owned());
    }
    if approved.is_empty() {
        return Err("Everything is already set up.".to_owned());
    }
    if !plan.enough_space {
        return Err("There is not enough free disk space for these downloads.".to_owned());
    }
    if !state.downloads.begin() {
        return Err("A download is already running.".to_owned());
    }
    let job = DownloadJob {
        app: app.clone(),
        control: state.downloads.clone(),
        writer: state.writer.clone(),
        inference: state.inference.clone(),
        monitor: state.monitor.clone(),
        models_dir: state.ai_paths.models_dir.clone(),
        cache_root: state.ai_paths.cache_root.clone(),
        // A model the user picked becomes the one in use once it is set up.
        activate: model
            .filter(|model| approved.iter().any(|artifact| model.owns(artifact)))
            .filter(|_| profile_id.is_some())
            .map(|model| model.profile_id),
    };
    let spawned = std::thread::Builder::new()
        .name("ai-download".to_owned())
        .spawn(move || job.run(&approved));
    if spawned.is_err() {
        state.downloads.set(AiDownloadStatusDto::default());
        return Err("The download could not start.".to_owned());
    }
    Ok(())
}

struct DownloadJob {
    app: AppHandle,
    control: Arc<DownloadControl>,
    writer: DatabaseWriter,
    inference: Arc<InferenceService>,
    monitor: Arc<RuntimeMonitor>,
    models_dir: PathBuf,
    cache_root: PathBuf,
    activate: Option<&'static str>,
}

impl DownloadJob {
    fn report(&self, status: AiDownloadStatusDto, last: &mut Instant, force: bool) {
        self.control.set(status.clone());
        if force || last.elapsed() >= PROGRESS_INTERVAL {
            *last = Instant::now();
            let _ = self.app.emit(PROGRESS_EVENT, status);
        }
    }

    fn finish(&self, stage: &str, message: String, result: Option<crate::ipc::AiSetupResultDto>) {
        let status = AiDownloadStatusDto {
            running: false,
            stage: stage.to_owned(),
            message: Some(message),
            result,
            ..self.control.status().unwrap_or_default()
        };
        self.report(status, &mut Instant::now(), true);
    }

    fn run(self, approved: &[&'static PinnedArtifact]) {
        let overall_total: u64 = approved.iter().map(|artifact| artifact.byte_length).sum();
        let Ok(downloader) = Downloader::new(concat!("Mochi/", env!("CARGO_PKG_VERSION"))) else {
            self.finish("failed", "The download could not start.".to_owned(), None);
            return;
        };
        let mut last = Instant::now() - PROGRESS_INTERVAL;
        let mut finished_bytes = 0;
        for artifact in approved {
            let fetched = downloader.fetch(
                artifact,
                &self.models_dir,
                &self.control.cancel,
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
                        overall_done: finished_bytes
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
            );
            match fetched {
                Ok(_) => finished_bytes += artifact.byte_length,
                Err(DownloadError::Cancelled) => {
                    self.finish(
                        "cancelled",
                        "Download cancelled. Finished files are kept and the rest resumes next time.".to_owned(),
                        None,
                    );
                    return;
                }
                Err(error) => {
                    tracing::warn!(artifact = artifact.id, %error, "AI download failed");
                    let message = match error {
                        DownloadError::Mismatch => format!(
                            "{} did not match its expected checksum and was discarded. Try again.",
                            artifact.description
                        ),
                        DownloadError::Io(_) => format!(
                            "{} could not be saved. Check free disk space and try again.",
                            artifact.description
                        ),
                        _ => format!(
                            "{} could not be downloaded. Check the internet connection and try again; finished files are kept.",
                            artifact.description
                        ),
                    };
                    self.finish("failed", message, None);
                    return;
                }
            }
        }
        self.report(
            AiDownloadStatusDto {
                running: true,
                stage: "installing".to_owned(),
                description: "Setting up the model and runtimes".to_owned(),
                overall_done: overall_total,
                overall_total,
                ..AiDownloadStatusDto::default()
            },
            &mut last,
            true,
        );
        let result = set_up_from_folder(
            &self.writer,
            &self.cache_root,
            &self.models_dir,
            &self.control.cancel,
            &mut |description: &str, done: u64, total: u64| {
                let status = AiDownloadStatusDto {
                    running: true,
                    stage: "installing".to_owned(),
                    description: description.to_owned(),
                    done,
                    total,
                    overall_done: overall_total,
                    overall_total,
                    ..AiDownloadStatusDto::default()
                };
                self.report(status, &mut last, false);
            },
        );
        match result {
            Ok(result) => {
                // Installed archives are no longer needed; the model stays.
                for artifact in approved {
                    if matches!(artifact.kind, ArtifactKind::Runtime | ArtifactKind::Support)
                        && result.installed_runtimes.iter().any(|backend| {
                            Some(ai_commands::backend_from_dto(backend)) == artifact.backend
                        })
                    {
                        let _ = std::fs::remove_file(self.models_dir.join(artifact.file_name));
                    }
                }
                let cuda_ready = result
                    .installed_runtimes
                    .iter()
                    .any(|backend| matches!(backend, crate::ipc::BackendDto::Cuda));
                let activate = self.activate.map(str::to_owned);
                let activated = activate.is_some()
                    && matches!(
                        self.writer.call_blocking(move |db| {
                            if !db
                                .model_profiles()?
                                .iter()
                                .any(|profile| Some(&profile.id) == activate.as_ref())
                            {
                                return Ok(false);
                            }
                            db.update_settings(SettingsPatch {
                                active_model_profile: Some(activate),
                                ..SettingsPatch::default()
                            })
                            .map(|_| true)
                        }),
                        Ok(Ok(true))
                    );
                if cuda_ready {
                    // Use the GPU the user just set up; CPU remains the fallback.
                    let _ = self.writer.call_blocking(|db| {
                        db.update_settings(SettingsPatch {
                            backend: Some(BackendPreference::Cuda),
                            ..SettingsPatch::default()
                        })
                    });
                }
                if cuda_ready || activated {
                    // Restart on the new model or backend at the next analysis.
                    self.inference.stop();
                    self.monitor.set(mochi_inference::RuntimeStatus::Stopped);
                }
                let message = if cuda_ready {
                    "AI is set up and will run on the NVIDIA GPU.".to_owned()
                } else {
                    "AI is set up.".to_owned()
                };
                self.finish("done", message, Some(result));
            }
            Err(message) => self.finish("failed", message, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use mochi_platform::{Architecture, CpuFeatures, MemoryInfo, NvidiaGpu, OsFamily, OsInfo};

    use super::*;

    fn host_with(family: OsFamily, gpu: bool) -> PlatformCapabilities {
        PlatformCapabilities {
            os: OsInfo::new(family, None, None, None),
            architecture: Architecture::current(),
            logical_cpus: Some(8),
            cpu_features: CpuFeatures::new([], []),
            memory: MemoryInfo {
                total_bytes: None,
                available_bytes: None,
            },
            nvidia: if gpu {
                NvidiaProbe::Detected {
                    gpus: vec![NvidiaGpu {
                        index: 0,
                        name: None,
                        pci_id: None,
                        driver_version: None,
                        compute_capability: None,
                        total_vram_bytes: Some(16 << 30),
                        free_vram_bytes: None,
                    }],
                }
            } else {
                NvidiaProbe::NotProbed
            },
        }
    }

    fn ids(needed: &[&PinnedArtifact]) -> Vec<&'static str> {
        needed.iter().map(|artifact| artifact.id).collect()
    }

    fn default() -> Option<&'static ModelPin> {
        model_pin(DEFAULT_MODEL_PROFILE_ID)
    }

    #[test]
    fn the_default_model_is_downloaded_until_a_model_is_set_up() {
        let pick = |requested, set_up: &[&str]| {
            model_to_download(requested, set_up).map(|pin| pin.map(|pin| pin.profile_id))
        };
        assert_eq!(pick(None, &[]), Ok(Some(DEFAULT_MODEL_PROFILE_ID)));
        // An existing Bonsai setup is kept; nothing new is downloaded unasked.
        assert_eq!(pick(None, &["bonsai-27b-q1_0"]), Ok(None));
        assert_eq!(
            pick(None, &["custom-gguf"]),
            Ok(Some(DEFAULT_MODEL_PROFILE_ID))
        );
        assert_eq!(
            pick(Some("qwen3vl-4b-q4_k_m"), &["bonsai-27b-q1_0"]),
            Ok(Some("qwen3vl-4b-q4_k_m"))
        );
        assert_eq!(
            pick(Some("qwen3vl-4b-q4_k_m"), &["qwen3vl-4b-q4_k_m"]),
            Ok(None)
        );
        assert!(pick(Some("unknown"), &[]).is_err());
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn only_the_chosen_model_files_are_listed() {
        let four = model_pin("qwen3vl-4b-q4_k_m");
        let (needed, _) = needed_artifacts(
            &host_with(OsFamily::Linux, false),
            four,
            &[Backend::Cpu],
            &[],
        );
        assert_eq!(
            ids(&needed),
            ["qwen3vl-4b-q4_k_m", "qwen3vl-4b-mmproj-q8_0"]
        );
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn a_fresh_windows_gpu_machine_needs_everything_for_windows() {
        let (needed, note) =
            needed_artifacts(&host_with(OsFamily::Windows, true), default(), &[], &[]);
        assert_eq!(
            ids(&needed),
            [
                "qwen3vl-2b-q4_k_m",
                "qwen3vl-2b-mmproj-q8_0",
                "prism-b10735-win-cpu-x64",
                "prism-b10735-win-cuda-13.3-x64",
                "cudart-win-cuda-13.3-x64"
            ]
        );
        assert!(note.is_none());
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn installed_parts_and_missing_gpus_are_skipped() {
        let (needed, _) = needed_artifacts(&host_with(OsFamily::Windows, false), None, &[], &[]);
        assert_eq!(ids(&needed), ["prism-b10735-win-cpu-x64"]);
        let (needed, _) = needed_artifacts(
            &host_with(OsFamily::Windows, true),
            None,
            &[Backend::Cpu],
            &[],
        );
        assert_eq!(
            ids(&needed),
            ["prism-b10735-win-cuda-13.3-x64", "cudart-win-cuda-13.3-x64"]
        );
        let (needed, note) =
            needed_artifacts(&host_with(OsFamily::Macos, true), default(), &[], &[]);
        assert_eq!(
            ids(&needed),
            ["qwen3vl-2b-q4_k_m", "qwen3vl-2b-mmproj-q8_0"]
        );
        assert!(note.is_some());
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn linux_cuda_is_offered_only_with_the_system_toolkit() {
        let (needed, note) = needed_artifacts(&host_with(OsFamily::Linux, true), None, &[], &[]);
        assert_eq!(
            ids(&needed),
            [
                "prism-b10735-linux-cpu-x64",
                "prism-b10735-linux-cuda-13.3-x64"
            ]
        );
        assert!(note.is_none());
        let missing = ["libcublas.so.13".to_owned()];
        let (needed, note) =
            needed_artifacts(&host_with(OsFamily::Linux, true), None, &[], &missing);
        assert_eq!(ids(&needed), ["prism-b10735-linux-cpu-x64"]);
        assert!(note.unwrap().contains("libcublas.so.13"));
        // Without an NVIDIA GPU the toolkit does not matter.
        let (_, note) = needed_artifacts(&host_with(OsFamily::Linux, false), None, &[], &missing);
        assert!(note.is_none());
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn the_plan_reserves_room_for_extracted_runtimes() {
        let (needed, _) = needed_artifacts(&host_with(OsFamily::Windows, true), None, &[], &[]);
        let directory = tempfile::tempdir().unwrap();
        let plan = plan_dto(&needed, None, directory.path());
        let total: u64 = needed.iter().map(|artifact| artifact.byte_length).sum();
        assert_eq!(plan.total_bytes, total);
        assert!(plan.required_bytes > total * 3);
        assert_eq!(plan.items[0].source, "github.com");
        assert!(plan.free_bytes.is_some());
    }
}
