//! Settings, hardware capabilities, model setup, and analysis control
//! commands (plan §6.3, §7.4, ADR 0008).

use std::sync::atomic::AtomicBool;

use std::path::Path;

use mochi_db::{
    AnalysisProgress, BackendPreference, DatabaseWriter, DbError, JobOrigin, Language,
    LibraryFilter, ModelProfileRecord, PooledReader, RuntimeRecord, SettingsPatch, Theme,
};
use mochi_indexer::{WorkLimits, host_parallelism};
use mochi_inference::artifacts::ArtifactKind;
use mochi_inference::{
    Backend, DEFAULT_MODEL_PROFILE_ID, MODELS, ModelPin, PROMPT_VERSION, RuntimeStatus,
    RuntimeTarget, catalog_for, model_pin, setup,
};
use mochi_platform::{Architecture, NvidiaProbe, OsFamily, PlatformCapabilities, path_key};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use crate::analysis::{
    AI_JOB_KINDS, RuntimeMonitor, active_model_identity, files_json, resolve_active_profile,
};
use crate::ipc::{
    AiSetupProgressDto, AiSetupResultDto, AnalysisPluginDto, AnalysisRequestDto, AnalysisScopeDto,
    AnalysisStatusDto, BackendDto, BackendOptionDto, GpuDto, HashingSettingsDto, LanguageDto,
    ModelProfileDto, ModelStateDto, PluginRunDto, RequiredFileDto, RuntimeStateDto, SettingsDto,
    SystemCapabilitiesDto, ThemeDto,
};
use crate::shell::{AppState, CommandResult, parse_id, read};

/// Largest scope one analysis request may freeze.
const MAX_ANALYSIS_SCOPE: u32 = 100_000;

const UPDATE_FAILED: &str = "The library could not be updated.";

fn theme_dto(theme: Theme) -> ThemeDto {
    match theme {
        Theme::System => ThemeDto::System,
        Theme::Light => ThemeDto::Light,
        Theme::Dark => ThemeDto::Dark,
    }
}

fn language_dto(language: Language) -> LanguageDto {
    match language {
        Language::System => LanguageDto::System,
        Language::En => LanguageDto::En,
        Language::Es => LanguageDto::Es,
    }
}

fn backend_dto(backend: Backend) -> BackendDto {
    match backend {
        Backend::Cpu => BackendDto::Cpu,
        Backend::Cuda => BackendDto::Cuda,
    }
}

fn settings_dto(settings: mochi_db::Settings) -> SettingsDto {
    SettingsDto {
        theme: theme_dto(settings.theme),
        language: language_dto(settings.language),
        backend: match settings.backend {
            BackendPreference::Cpu => BackendDto::Cpu,
            BackendPreference::Cuda => BackendDto::Cuda,
        },
        active_model_profile: settings.active_model_profile,
        analysis_paused: settings.analysis_paused,
    }
}

/// The runtime builds that fit this machine (ADR 0018).
pub(crate) fn runtime_target(capabilities: &PlatformCapabilities) -> Option<RuntimeTarget> {
    match (&capabilities.os.family, &capabilities.architecture) {
        (OsFamily::Windows, Architecture::X86_64) => Some(RuntimeTarget::WindowsX64),
        (OsFamily::Linux, Architecture::X86_64) => Some(RuntimeTarget::LinuxX64),
        _ => None,
    }
}

/// System libraries the CUDA runtime for this machine needs but the loader
/// cannot find. Checked on each call, so installing the toolkit while Mochi
/// runs is noticed.
pub(crate) async fn missing_cuda_libraries(capabilities: &PlatformCapabilities) -> Vec<String> {
    let libraries = mochi_inference::system_libraries(runtime_target(capabilities), Backend::Cuda);
    tauri::async_runtime::spawn_blocking(move || {
        mochi_platform::missing_system_libraries(libraries)
    })
    .await
    .unwrap_or_else(|_| {
        libraries
            .iter()
            .map(|library| (*library).to_owned())
            .collect()
    })
}

/// Pinned runtime files of `kinds` for `backend` that belong on `target`.
fn required_files(
    target: Option<RuntimeTarget>,
    kinds: &[ArtifactKind],
    backend: Option<Backend>,
) -> Vec<RequiredFileDto> {
    catalog_for(target)
        .filter(|artifact| kinds.contains(&artifact.kind) && artifact.backend == backend)
        .map(|artifact| RequiredFileDto {
            file_name: artifact.file_name.to_owned(),
            description: artifact.description.to_owned(),
            size_bytes: artifact.byte_length,
        })
        .collect()
}

fn runtime_files(target: Option<RuntimeTarget>, backend: Backend) -> Vec<RequiredFileDto> {
    required_files(
        target,
        &[ArtifactKind::Runtime, ArtifactKind::Support],
        Some(backend),
    )
}

/// Decide which backends can run here and which one to recommend. Rust
/// owns this rule (ADR 0008, ADR 0018): CUDA is recommended only where a
/// CUDA runtime is pinned, with an NVIDIA GPU that has enough memory, the
/// system libraries that runtime loads, and both the CUDA runtime and the
/// CPU fallback installed; otherwise CPU.
pub(crate) fn backend_options(
    capabilities: &PlatformCapabilities,
    model: &ModelPin,
    installed: &[Backend],
    missing_cuda_libraries: &[String],
) -> Vec<BackendOptionDto> {
    let target = runtime_target(capabilities);
    let cuda_pinned = catalog_for(target).any(|artifact| {
        artifact.kind == ArtifactKind::Runtime && artifact.backend == Some(Backend::Cuda)
    });
    let cpu_installed = installed.contains(&Backend::Cpu);
    let cuda_installed = installed.contains(&Backend::Cuda);
    let best_vram = match &capabilities.nvidia {
        NvidiaProbe::Detected { gpus } => gpus.iter().filter_map(|gpu| gpu.total_vram_bytes).max(),
        _ => None,
    };
    let has_nvidia =
        matches!(&capabilities.nvidia, NvidiaProbe::Detected { gpus } if !gpus.is_empty());
    let cuda_reason = if !cuda_pinned {
        Some("The CUDA runtime is not available for this system yet.".to_owned())
    } else if !has_nvidia {
        Some("No NVIDIA GPU was detected.".to_owned())
    } else if best_vram.is_some_and(|bytes| bytes < model.min_cuda_vram_bytes) {
        Some(format!(
            "The GPU needs at least {} GB of memory for this model.",
            model.min_cuda_vram_bytes / (1024 * 1024 * 1024)
        ))
    } else if !missing_cuda_libraries.is_empty() {
        Some(cuda_toolkit_reason(missing_cuda_libraries))
    } else if !cuda_installed {
        Some("The CUDA runtime is not installed yet.".to_owned())
    } else if !cpu_installed {
        Some(
            "The CPU runtime must be installed too; it is the fallback if the GPU fails."
                .to_owned(),
        )
    } else {
        None
    };
    let cpu_reason = (!cpu_installed).then_some("The CPU runtime is not installed yet.");
    let cuda_available = cuda_reason.is_none();
    vec![
        BackendOptionDto {
            backend: BackendDto::Cuda,
            label: "NVIDIA GPU (CUDA)".to_owned(),
            available: cuda_available,
            reason: cuda_reason,
            runtime_installed: cuda_installed,
            verified: false,
            images_per_hour: f64::from(model.reference_cuda_images_per_hour),
            rate_source: "reference".to_owned(),
            quality_note: Some(
                "Validated on one test machine; not yet certified for this GPU.".to_owned(),
            ),
            recommended: cuda_available,
            required_files: runtime_files(target, Backend::Cuda),
        },
        BackendOptionDto {
            backend: BackendDto::Cpu,
            label: "Processor (CPU)".to_owned(),
            available: cpu_reason.is_none(),
            reason: cpu_reason.map(str::to_owned),
            runtime_installed: cpu_installed,
            verified: false,
            images_per_hour: f64::from(model.reference_cpu_images_per_hour),
            rate_source: "reference".to_owned(),
            quality_note: Some(format!(
                "Works everywhere, but about {} times slower than a GPU.",
                (f64::from(model.reference_cuda_images_per_hour)
                    / f64::from(model.reference_cpu_images_per_hour.max(1)))
                .round()
            )),
            recommended: !cuda_available,
            required_files: runtime_files(target, Backend::Cpu),
        },
    ]
}

/// Why the CUDA runtime cannot be used yet when the system toolkit is missing.
pub(crate) fn cuda_toolkit_reason(missing: &[String]) -> String {
    format!(
        "Install the NVIDIA CUDA toolkit to use the GPU; {} could not be found.",
        missing.join(" and ")
    )
}

fn installed_backends(runtimes: &[RuntimeRecord]) -> Vec<Backend> {
    runtimes
        .iter()
        .filter_map(|runtime| Backend::parse(&runtime.backend))
        .collect()
}

fn gpu_probe_name(probe: &NvidiaProbe) -> &'static str {
    match probe {
        NvidiaProbe::NotProbed => "notProbed",
        NvidiaProbe::Unavailable { .. } => "unavailable",
        NvidiaProbe::Detected { .. } => "detected",
    }
}

/// The analysis part of the dashboard: queue, current image, runtime state,
/// and a rate and ETA from recent analyses.
pub(crate) fn analysis_status(
    reader: &PooledReader,
    monitor: &RuntimeMonitor,
) -> Result<AnalysisStatusDto, DbError> {
    let AnalysisProgress {
        queued,
        running,
        failed,
        cancelled,
        completed,
        current,
        recent_mean_ms,
    } = reader.analysis_progress()?;
    let paused = reader.settings()?.analysis_paused;
    let current_file = current
        .as_ref()
        .map(|current| reader.asset_label(current.asset_id))
        .transpose()?
        .flatten()
        .map(|path| crate::ipc::file_name(&path));
    let (runtime, backend, runtime_reason) = match monitor.get() {
        RuntimeStatus::Stopped => (RuntimeStateDto::Stopped, None, None),
        RuntimeStatus::Starting(backend) => {
            (RuntimeStateDto::Starting, Some(backend_dto(backend)), None)
        }
        RuntimeStatus::Ready(backend) => (RuntimeStateDto::Ready, Some(backend_dto(backend)), None),
        RuntimeStatus::FellBack { reason } => (
            RuntimeStateDto::FellBack,
            Some(BackendDto::Cpu),
            Some(reason),
        ),
        RuntimeStatus::Failed { reason } => (RuntimeStateDto::Failed, None, Some(reason)),
    };
    let mean_ms = recent_mean_ms.filter(|mean| *mean > 0);
    #[allow(clippy::cast_precision_loss)]
    let images_per_hour = mean_ms.map(|mean| 3_600_000.0 / mean as f64);
    let eta_seconds = mean_ms
        .filter(|_| queued + running > 0)
        .map(|mean| (queued + running).saturating_mul(mean) / 1000);
    Ok(AnalysisStatusDto {
        queued,
        running,
        failed,
        cancelled,
        completed,
        paused,
        current_asset_id: current.as_ref().map(|current| current.asset_id.to_string()),
        current_file,
        current_started_at: current.map(|current| current.started_at),
        runtime,
        backend,
        runtime_reason,
        images_per_hour,
        eta_seconds,
    })
}

pub(crate) async fn write<T, F>(state: &State<'_, AppState>, command: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut mochi_db::Database) -> Result<T, DbError> + Send + 'static,
{
    match state.writer.call(command).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(DbError::UnknownAsset)) => {
            Err("Some images are no longer in the library.".to_owned())
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "settings or analysis update failed");
            Err(UPDATE_FAILED.to_owned())
        }
        Err(_) => Err(UPDATE_FAILED.to_owned()),
    }
}

/// Stop the runtime off the async threads; it may be finishing an image.
async fn restart_runtime(state: &State<'_, AppState>) {
    let inference = state.inference.clone();
    let monitor = state.monitor.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        inference.stop();
        monitor.set(RuntimeStatus::Stopped);
    })
    .await;
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CommandResult<SettingsDto> {
    read(&state, |reader| reader.settings().map(settings_dto)).await
}

/// Save the theme, language, and preferred backend. Pause state and the active
/// model have their own commands. Changing the backend never re-queues work.
#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: SettingsDto,
) -> CommandResult<SettingsDto> {
    let backend = match settings.backend {
        BackendDto::Cpu => BackendPreference::Cpu,
        BackendDto::Cuda => BackendPreference::Cuda,
    };
    let theme = match settings.theme {
        ThemeDto::System => Theme::System,
        ThemeDto::Light => Theme::Light,
        ThemeDto::Dark => Theme::Dark,
    };
    let language = match settings.language {
        LanguageDto::System => Language::System,
        LanguageDto::En => Language::En,
        LanguageDto::Es => Language::Es,
    };
    let (previous, saved) = write(&state, move |db| {
        let previous = db.settings()?.backend;
        let saved = db.update_settings(SettingsPatch {
            theme: Some(theme),
            language: Some(language),
            backend: Some(backend),
            ..SettingsPatch::default()
        })?;
        Ok((previous, saved))
    })
    .await?;
    if previous != saved.backend {
        restart_runtime(&state).await;
    }
    Ok(settings_dto(saved))
}

/// Hashing streams for Settings, with the range this computer allows.
#[tauri::command]
pub async fn get_hashing_settings(state: State<'_, AppState>) -> CommandResult<HashingSettingsDto> {
    read(&state, |reader| reader.settings())
        .await
        .map(|settings| hashing_settings_dto(settings.hash_streams))
}

/// Save the number of simultaneous hash streams, or `None` to size them for
/// this computer. The new limit applies to hashing already in progress.
#[tauri::command]
pub async fn set_hash_streams(
    state: State<'_, AppState>,
    streams: Option<u32>,
) -> CommandResult<HashingSettingsDto> {
    let max = WorkLimits::max_streams(host_parallelism());
    if streams.is_some_and(|streams| streams == 0 || streams as usize > max) {
        return Err("invalid number of hashing streams".to_owned());
    }
    let saved = write(&state, move |db| {
        db.update_settings(SettingsPatch {
            hash_streams: Some(streams),
            ..SettingsPatch::default()
        })
    })
    .await?;
    state
        .work_limiter
        .set_limits(crate::work_limits(saved.hash_streams));
    Ok(hashing_settings_dto(saved.hash_streams))
}

fn hashing_settings_dto(streams: Option<u32>) -> HashingSettingsDto {
    let parallelism = host_parallelism();
    let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
    HashingSettingsDto {
        streams,
        automatic: count(WorkLimits::automatic(parallelism).global),
        max: count(WorkLimits::max_streams(parallelism)),
    }
}

/// The detected hardware, probed once per launch (`nvidia-smi` can take
/// seconds, so it runs on the blocking pool).
pub(crate) async fn capabilities(
    state: &State<'_, AppState>,
) -> CommandResult<PlatformCapabilities> {
    let capabilities = state.capabilities.clone();
    tauri::async_runtime::spawn_blocking(move || {
        capabilities
            .get_or_init(|| mochi_platform::detect(&mochi_platform::DetectOptions::default()))
            .clone()
    })
    .await
    .map_err(|_| "the hardware could not be detected".to_owned())
}

pub(crate) fn backend_from_dto(backend: &BackendDto) -> Backend {
    match backend {
        BackendDto::Cpu => Backend::Cpu,
        BackendDto::Cuda => Backend::Cuda,
    }
}

/// Detect the hardware (once per launch; `nvidia-smi` can take seconds) and
/// evaluate each backend against what is installed.
#[tauri::command]
pub async fn get_system_capabilities(
    state: State<'_, AppState>,
) -> CommandResult<SystemCapabilitiesDto> {
    let capabilities = capabilities(&state).await?;
    let (runtimes, model) = read(&state, |reader| {
        let profiles = reader.model_profiles()?;
        let active = reader.settings()?.active_model_profile;
        let model = resolve_active_profile(active.as_deref(), &profiles)
            .and_then(|profile| model_pin(&profile.id))
            .or_else(|| model_pin(DEFAULT_MODEL_PROFILE_ID))
            .unwrap_or(&MODELS[0]);
        Ok((reader.installed_runtimes()?, model))
    })
    .await?;
    let gpus = match &capabilities.nvidia {
        NvidiaProbe::Detected { gpus } => gpus
            .iter()
            .map(|gpu| GpuDto {
                name: gpu.name.clone(),
                memory_bytes: gpu.total_vram_bytes,
                driver_version: gpu.driver_version.as_ref().map(ToString::to_string),
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(SystemCapabilitiesDto {
        os: capabilities
            .os
            .name
            .clone()
            .unwrap_or_else(|| format!("{:?}", capabilities.os.family)),
        architecture: format!("{:?}", capabilities.architecture),
        logical_cpus: capabilities.logical_cpus,
        cpu_features: capabilities
            .cpu_features
            .present()
            .map(|feature| format!("{feature:?}"))
            .collect(),
        memory_bytes: capabilities.memory.total_bytes,
        gpu_probe: gpu_probe_name(&capabilities.nvidia).to_owned(),
        gpus,
        backends: backend_options(
            &capabilities,
            model,
            &installed_backends(&runtimes),
            &missing_cuda_libraries(&capabilities).await,
        ),
    })
}

fn model_profiles_dto(
    profiles: &[ModelProfileRecord],
    active: Option<&str>,
) -> Vec<ModelProfileDto> {
    let active = resolve_active_profile(active, profiles).map(|profile| profile.id.as_str());
    MODELS
        .iter()
        .map(|pin| {
            let installed = profiles.iter().find(|profile| profile.id == pin.profile_id);
            let state = match installed {
                None => ModelStateDto::NotInstalled,
                Some(_) if active == Some(pin.profile_id) => ModelStateDto::Active,
                Some(_) => ModelStateDto::Installed,
            };
            ModelProfileDto {
                id: pin.profile_id.to_owned(),
                name: pin.name.to_owned(),
                description: pin.description.to_owned(),
                size_bytes: pin.byte_length(),
                state,
                verified: true,
                verified_at: installed.map(|profile| profile.verified_at.clone()),
                required_files: pin
                    .files()
                    .iter()
                    .map(|artifact| RequiredFileDto {
                        file_name: artifact.file_name.to_owned(),
                        description: artifact.description.to_owned(),
                        size_bytes: artifact.byte_length,
                    })
                    .collect(),
            }
        })
        .collect()
}

#[tauri::command]
pub async fn list_model_profiles(
    state: State<'_, AppState>,
) -> CommandResult<Vec<ModelProfileDto>> {
    read(&state, |reader| {
        let active = reader.settings()?.active_model_profile;
        Ok(model_profiles_dto(
            &reader.model_profiles()?,
            active.as_deref(),
        ))
    })
    .await
}

/// Make a verified profile the one new analyses use. Existing analyses are
/// kept and nothing is re-queued (plan §6.3).
#[tauri::command]
pub async fn activate_model(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    write(&state, move |db| {
        if !db.model_profiles()?.iter().any(|profile| profile.id == id) {
            return Err(DbError::InvalidStoredValue("model profile"));
        }
        db.update_settings(SettingsPatch {
            active_model_profile: Some(Some(id)),
            ..SettingsPatch::default()
        })
        .map(|_| ())
    })
    .await
    .map_err(|_| "Set up this model before activating it.".to_owned())?;
    restart_runtime(&state).await;
    Ok(())
}

/// Ask for the folder that holds the downloaded model and runtime files,
/// verify every pinned file found there by SHA-256, keep the model where it
/// is, and install runtimes under the cache. Nothing unverified is recorded.
#[tauri::command]
pub async fn locate_ai_files(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Option<AiSetupResultDto>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Choose the folder with the AI model files")
        .pick_folder(move |folder| {
            let _ = sender.send(folder);
        });
    let Some(folder) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let folder = folder
        .into_path()
        .map_err(|_| "the chosen folder is not a local path".to_owned())?;
    let writer = state.writer.clone();
    let cache_root = state.ai_paths.cache_root.clone();
    let events = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let cancel = AtomicBool::new(false);
        set_up_from_folder(
            &writer,
            &cache_root,
            &folder,
            &cancel,
            &mut |description: &str, done: u64, total: u64| {
                let _ = events.emit(
                    "ai-setup-progress",
                    AiSetupProgressDto {
                        description: description.to_owned(),
                        done,
                        total,
                    },
                );
            },
        )
    })
    .await
    .map_err(|_| "the files could not be checked".to_owned())??;
    Ok(Some(result))
}

/// Verify every pinned file in `folder` by SHA-256, keep the model where it
/// is, install runtimes under the cache, and record what was verified.
/// Nothing unverified is recorded. Runs on a blocking thread.
pub(crate) fn set_up_from_folder(
    writer: &DatabaseWriter,
    cache_root: &Path,
    folder: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn setup::SetupProgress,
) -> CommandResult<AiSetupResultDto> {
    const FAILED: &str = "The AI files could not be set up.";
    let (runtimes_before, model_before, active_before) = writer
        .call_blocking(|db| {
            Ok::<_, DbError>((
                db.installed_runtimes()?,
                db.model_profiles()?,
                db.settings()?.active_model_profile,
            ))
        })
        .map_err(|_| FAILED.to_owned())?
        .map_err(|_| FAILED.to_owned())?;
    let already: Vec<&str> = runtimes_before
        .iter()
        .map(|runtime| runtime.artifact_id.as_str())
        .collect();
    let model_set_up = model_before
        .iter()
        .any(|profile| model_pin(&profile.id).is_some());
    let found = setup::discover(folder);
    // A pinned model whose file or projector is in the folder is the one
    // the user is setting up; with neither, the default model is expected.
    let mut expected: Vec<&ModelPin> = MODELS
        .iter()
        .filter(|pin| found.iter().any(|item| pin.owns(item.artifact)))
        .collect();
    if expected.is_empty() && !model_set_up {
        expected.extend(model_pin(DEFAULT_MODEL_PROFILE_ID));
    }
    // Files already set up are not reported as missing.
    let missing: Vec<String> = catalog_for(RuntimeTarget::current())
        .filter(|artifact| !found.iter().any(|item| item.artifact.id == artifact.id))
        .filter(|artifact| match artifact.kind {
            ArtifactKind::Model | ArtifactKind::Projector => {
                expected.iter().any(|pin| pin.owns(artifact))
                    && !model_before.iter().any(|profile| {
                        expected
                            .iter()
                            .any(|pin| pin.profile_id == profile.id && pin.owns(artifact))
                    })
            }
            ArtifactKind::Runtime | ArtifactKind::Support => {
                !runtimes_before.iter().any(|runtime| {
                    Some(runtime.backend.as_str()) == artifact.backend.map(Backend::as_str)
                })
            }
        })
        .map(|artifact| artifact.description.to_owned())
        .collect();
    let map_error = |error: mochi_inference::ArtifactError| {
        tracing::warn!(%error, "AI setup failed");
        match error {
            mochi_inference::ArtifactError::Mismatch => {
                "A file does not match the expected download. Download it again.".to_owned()
            }
            mochi_inference::ArtifactError::Cancelled => "Setup was cancelled.".to_owned(),
            _ => FAILED.to_owned(),
        }
    };
    // Models already set up were verified then; only new ones are hashed.
    let new_models: Vec<setup::FoundArtifact> = found
        .iter()
        .filter(|item| {
            !model_before
                .iter()
                .any(|profile| model_pin(&profile.id).is_some_and(|pin| pin.owns(item.artifact)))
        })
        .cloned()
        .collect();
    let models = setup::verify_models(&new_models, cancel, progress).map_err(map_error)?;
    let runtimes = setup::install_runtimes(&found, cache_root, &already, cancel, progress)
        .map_err(map_error)?;
    let model_ready = !models.is_empty() || model_set_up;
    // Keep using the model that was in use: a newly found model becomes
    // active only when the user chooses it (plan §6.3).
    let keep_active = active_before
        .is_none()
        .then(|| resolve_active_profile(None, &model_before).map(|profile| profile.id.clone()));
    let installed_runtimes = runtimes
        .iter()
        .map(|(_, runtime)| backend_dto(runtime.backend))
        .collect();
    let cache_root = cache_root.to_path_buf();
    let recorded = writer.call_blocking(move |db| {
        if let Some(Some(id)) = keep_active {
            db.update_settings(SettingsPatch {
                active_model_profile: Some(Some(id)),
                ..SettingsPatch::default()
            })?;
        }
        for (pin, model) in &models {
            db.record_model_profile(&ModelProfileRecord {
                id: pin.profile_id.to_owned(),
                // Migration 0009 names every pinned model kind `bonsai`,
                // after the first one; the profile id says which (ADR 0037).
                kind: "bonsai".to_owned(),
                model_identity: pin.identity.to_owned(),
                model_path_key: path_key(&model.model).as_bytes().to_vec(),
                projector_path_key: path_key(&model.projector).as_bytes().to_vec(),
                verified_at: String::new(),
            })?;
        }
        for (artifact, runtime) in &runtimes {
            let relative = runtime
                .directory
                .strip_prefix(&cache_root)
                .map_err(|_| DbError::InvalidStoredValue("runtime directory"))?
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            db.record_runtime(&RuntimeRecord {
                backend: runtime.backend.as_str().to_owned(),
                artifact_id: artifact.id.to_owned(),
                rel_dir: relative,
                files_json: files_json(&runtime.files),
                verified_at: String::new(),
            })?;
        }
        Ok::<_, DbError>(())
    });
    if !matches!(recorded, Ok(Ok(()))) {
        return Err(FAILED.to_owned());
    }
    Ok(AiSetupResultDto {
        model_ready,
        installed_runtimes,
        missing,
    })
}

async fn scope_assets(
    state: &State<'_, AppState>,
    scope: AnalysisScopeDto,
) -> CommandResult<Vec<uuid::Uuid>> {
    let filter = match scope {
        AnalysisScopeDto::Assets { asset_ids } => {
            if asset_ids.len() > MAX_ANALYSIS_SCOPE as usize {
                return Err("Too many images for one request.".to_owned());
            }
            return asset_ids.iter().map(|id| parse_id(id)).collect();
        }
        AnalysisScopeDto::Group { group_id } => LibraryFilter {
            group_id: Some(parse_id(&group_id)?),
            ..LibraryFilter::default()
        },
        AnalysisScopeDto::Filter { filter } => LibraryFilter::try_from(*filter)?,
    };
    // Frozen now: images added later are not part of this request.
    read(state, move |reader| {
        reader.matching_asset_ids(&filter, MAX_ANALYSIS_SCOPE)
    })
    .await
}

/// Queue analysis for a scope (plan §7.4). Idempotent per logical asset.
#[tauri::command]
pub async fn analyze_assets(
    state: State<'_, AppState>,
    scope: AnalysisScopeDto,
) -> CommandResult<AnalysisRequestDto> {
    let ids = scope_assets(&state, scope).await?;
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
    )
    .unwrap_or(i64::MAX);
    let scene_ready = state.scene.embedder().is_active();
    let animals_ready = state.animals.is_active();
    let request = write(&state, move |db| {
        let descriptions = active_model_identity(db)?
            .map(|identity| {
                db.request_analysis(&ids, &identity, PROMPT_VERSION, JobOrigin::User, now)
            })
            .transpose()?;
        let scene = if scene_ready && db.scene_pack_enabled()? {
            Some(db.request_embeddings(&ids, crate::SCENE_MODEL, JobOrigin::User)?)
        } else {
            None
        };
        // Images without a scene embedding yet are queued for animals when
        // their embedding is stored.
        let animals = if animals_ready && db.animal_pack_enabled()? {
            Some(db.request_animals(&ids, JobOrigin::User)?)
        } else {
            None
        };
        Ok::<_, DbError>((descriptions, scene, animals))
    })
    .await?;
    let (descriptions, scene, animals) = request;
    if descriptions.is_none() && scene.is_none() {
        return Err(
            "Set up scene tags or the AI model in Settings before analyzing images.".to_owned(),
        );
    }
    state.waker.wake();
    let descriptions = descriptions.unwrap_or_default();
    Ok(AnalysisRequestDto {
        queued: descriptions.queued,
        already_analyzed: descriptions.already_analyzed,
        already_queued: descriptions.already_queued,
        scene_queued: scene.map_or(0, |scene| scene.queued),
        scene_already: scene.map_or(0, |scene| scene.already),
        animal_queued: animals.map_or(0, |animals| animals.queued),
    })
}

async fn set_paused(state: &State<'_, AppState>, paused: bool) -> CommandResult<()> {
    write(state, move |db| {
        db.update_settings(SettingsPatch {
            analysis_paused: Some(paused),
            ..SettingsPatch::default()
        })
        .map(|_| ())
    })
    .await?;
    for kind in AI_JOB_KINDS {
        state.control.set_kind_paused(kind, paused);
    }
    Ok(())
}

/// Pause analysis only; the image in progress finishes, and scanning,
/// hashing, and previews continue. Survives restart.
#[tauri::command]
pub async fn pause_analysis(state: State<'_, AppState>) -> CommandResult<()> {
    set_paused(&state, true).await
}

#[tauri::command]
pub async fn resume_analysis(state: State<'_, AppState>) -> CommandResult<()> {
    set_paused(&state, false).await
}

/// Cancel every queued analysis. The image in progress finishes and its
/// result is kept, as are all completed analyses. Returns how many were
/// cancelled.
#[tauri::command]
pub async fn cancel_analysis(state: State<'_, AppState>) -> CommandResult<u64> {
    let cancelled = write(&state, |db| {
        let mut cancelled = 0;
        for kind in AI_JOB_KINDS {
            cancelled += db.cancel_jobs_of_kind(kind, None)?;
        }
        Ok(cancelled)
    })
    .await?;
    Ok(u64::try_from(cancelled).unwrap_or(u64::MAX))
}

/// Every analysis plugin with its switch and result counts (ADR 0025).
#[tauri::command]
pub async fn list_analysis_plugins(
    state: State<'_, AppState>,
) -> CommandResult<Vec<AnalysisPluginDto>> {
    let plugins = read(&state, |reader| reader.plugin_overview()).await?;
    Ok(plugins.into_iter().map(AnalysisPluginDto::from).collect())
}

/// Turn a plugin on or off. Its tags appear or disappear as the affected
/// images are re-projected; no model work is queued.
#[tauri::command]
pub async fn set_analysis_plugin_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> CommandResult<Vec<AnalysisPluginDto>> {
    if mochi_core::plugins::plugin(&id).is_none() {
        return Err("unknown analysis plugin".to_owned());
    }
    let plugins = write(&state, move |db| {
        db.set_plugin_enabled(&id, enabled)?;
        db.plugin_overview()
    })
    .await?;
    state.waker.wake();
    Ok(plugins.into_iter().map(AnalysisPluginDto::from).collect())
}

/// **Run on analyzed images**: give every analyzed image that shows the
/// plugin's subject a result, computed now or queued for the active model.
#[tauri::command]
pub async fn run_analysis_plugin(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<PluginRunDto> {
    if mochi_core::plugins::plugin(&id).is_none() {
        return Err("unknown analysis plugin".to_owned());
    }
    let run = write(&state, move |db| {
        let Some(identity) = active_model_identity(db)? else {
            return Ok(None);
        };
        db.run_plugin_on_analyzed(&id, &identity).map(Some)
    })
    .await?
    .ok_or_else(|| "Set up the AI model in Settings before running plugins.".to_owned())?;
    state.waker.wake();
    Ok(PluginRunDto {
        queued: run.queued,
        computed: run.computed,
        skipped: run.skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochi_platform::{Architecture, CpuFeatures, MemoryInfo, NvidiaGpu, OsInfo};

    fn default_model() -> &'static ModelPin {
        model_pin(DEFAULT_MODEL_PROFILE_ID).unwrap()
    }

    #[test]
    fn each_model_brings_its_own_rates_and_gpu_memory_need() {
        let bonsai = model_pin("bonsai-27b-q1_0").unwrap();
        let both = [Backend::Cpu, Backend::Cuda];
        let small_gpu = host(OsFamily::Windows, gpu(4));
        let fast = backend_options(&small_gpu, default_model(), &both, &[]);
        assert!(fast[0].available, "4 GB is enough for the default model");
        let slow = backend_options(&small_gpu, bonsai, &both, &[]);
        assert!(slow[0].reason.as_deref().unwrap().contains("at least 6 GB"));
        assert!(fast[1].images_per_hour > slow[1].images_per_hour * 10.0);
        assert!(
            slow[1]
                .quality_note
                .as_deref()
                .unwrap()
                .contains("33 times")
        );
    }

    fn host(family: OsFamily, nvidia: NvidiaProbe) -> PlatformCapabilities {
        PlatformCapabilities {
            os: OsInfo::new(family, None, None, None),
            architecture: Architecture::current(),
            logical_cpus: Some(16),
            cpu_features: CpuFeatures::new([], []),
            memory: MemoryInfo {
                total_bytes: Some(64 << 30),
                available_bytes: None,
            },
            nvidia,
        }
    }

    fn gpu(vram_gib: u64) -> NvidiaProbe {
        NvidiaProbe::Detected {
            gpus: vec![NvidiaGpu {
                index: 0,
                name: Some("GPU".into()),
                pci_id: None,
                driver_version: None,
                compute_capability: None,
                total_vram_bytes: Some(vram_gib << 30),
                free_vram_bytes: None,
            }],
        }
    }

    fn pick(options: &[BackendOptionDto], backend: BackendDto) -> &BackendOptionDto {
        options
            .iter()
            .find(|option| option.backend == backend)
            .unwrap()
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn cuda_is_recommended_only_with_a_capable_gpu_and_both_runtimes() {
        let both = [Backend::Cpu, Backend::Cuda];
        for family in [OsFamily::Windows, OsFamily::Linux] {
            let ready = backend_options(&host(family, gpu(16)), default_model(), &both, &[]);
            assert!(pick(&ready, BackendDto::Cuda).recommended);
            assert!(!pick(&ready, BackendDto::Cpu).recommended);
        }

        for (capabilities, installed, reason) in [
            (
                host(OsFamily::Macos, gpu(16)),
                &both[..],
                "not available for this system",
            ),
            (
                host(OsFamily::Windows, NvidiaProbe::NotProbed),
                &both[..],
                "No NVIDIA GPU",
            ),
            (host(OsFamily::Windows, gpu(2)), &both[..], "at least 3 GB"),
            (
                host(OsFamily::Windows, gpu(16)),
                &[Backend::Cpu][..],
                "CUDA runtime is not installed",
            ),
            (
                host(OsFamily::Windows, gpu(16)),
                &[Backend::Cuda][..],
                "fallback",
            ),
        ] {
            let options = backend_options(&capabilities, default_model(), installed, &[]);
            let cuda = pick(&options, BackendDto::Cuda);
            assert!(!cuda.available && !cuda.recommended);
            assert!(cuda.reason.as_deref().unwrap().contains(reason), "{reason}");
            assert!(pick(&options, BackendDto::Cpu).recommended);
        }
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn a_missing_cuda_toolkit_names_the_libraries() {
        let both = [Backend::Cpu, Backend::Cuda];
        let missing = ["libcudart.so.13".to_owned(), "libcublas.so.13".to_owned()];
        let options = backend_options(
            &host(OsFamily::Linux, gpu(16)),
            default_model(),
            &both,
            &missing,
        );
        let cuda = pick(&options, BackendDto::Cuda);
        assert!(!cuda.available);
        assert!(
            cuda.reason
                .as_deref()
                .unwrap()
                .contains("libcudart.so.13 and libcublas.so.13")
        );
        assert!(pick(&options, BackendDto::Cpu).recommended);
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn each_backend_lists_the_files_its_runtime_is_installed_from() {
        let options = backend_options(
            &host(OsFamily::Windows, NvidiaProbe::NotProbed),
            default_model(),
            &[],
            &[],
        );
        let names = |backend| -> Vec<String> {
            pick(&options, backend)
                .required_files
                .iter()
                .map(|file| file.file_name.clone())
                .collect()
        };
        assert_eq!(
            names(BackendDto::Cpu),
            ["llama-prism-b10735-842b188-bin-win-cpu-x64.zip"]
        );
        assert_eq!(
            names(BackendDto::Cuda),
            [
                "llama-prism-b10735-842b188-bin-win-cuda-13.3-x64.zip",
                "cudart-llama-bin-win-cuda-13.3-x64.zip"
            ]
        );
        assert_eq!(model_profiles_dto(&[], None)[0].required_files.len(), 2);

        let options = backend_options(
            &host(OsFamily::Linux, NvidiaProbe::NotProbed),
            default_model(),
            &[],
            &[],
        );
        let names = |backend| -> Vec<String> {
            pick(&options, backend)
                .required_files
                .iter()
                .map(|file| file.file_name.clone())
                .collect()
        };
        assert_eq!(
            names(BackendDto::Cpu),
            ["llama-prism-b10735-842b188-bin-ubuntu-x64.tar.gz"]
        );
        assert_eq!(
            names(BackendDto::Cuda),
            ["llama-prism-b10735-842b188-bin-linux-cuda-13.3-x64.tar.gz"]
        );
    }

    #[test]
    fn cpu_needs_its_runtime() {
        let options = backend_options(
            &host(OsFamily::Windows, NvidiaProbe::NotProbed),
            default_model(),
            &[],
            &[],
        );
        let cpu = pick(&options, BackendDto::Cpu);
        assert!(!cpu.available);
        assert!(cpu.reason.is_some());
    }
}
