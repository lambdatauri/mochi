//! The Tauri shell: application state, commands, the preview protocol, and
//! refresh events. SQLite stays authoritative; events only tell the
//! interface to re-read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mochi_cache::PreviewCache;
use mochi_core::preview::PreviewFormat;
use mochi_core::{CacheRelativePath, JobKind, PlatformPaths};
use mochi_db::{
    Database, DatabaseWriter, DbError, FacetIndex, PreviewRecord, ReadPool, ReadPoolOptions,
    SourceRemovalMode, WriterError,
};
use mochi_indexer::{HashThroughput, WorkLimiter};
use mochi_inference::InferenceService;
use mochi_jobs::{
    Clock, JobWaker, RunnerConfig, RunnerControl, ShutdownTrigger, SystemClock, shutdown_channel,
};
use mochi_platform::{ChildContainment, NativePlatformPaths, PlatformCapabilities};
use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::analysis::{AI_JOB_KINDS, AiPaths, AnalysisJobHandler, RuntimeMonitor};
use crate::ipc::{
    AddedSourceDto, AssetDetailDto, DashboardDto, FolderHashingDto, RelocateOutcomeDto,
    RemovedSourceDto, SourceDto, SourceRemovalImpactDto, SystemAccentDto,
};
use crate::monitor::{SourceAvailability, SourceMonitor};
use crate::plugins::PluginJobHandler;
use crate::storage::{Folder, StorageFolders};
use crate::{
    AddSourceError, IndexingConcurrency, ProcessPreviewGenerator, RelocateSourceError,
    SourceService, WorkerCommand, ai_commands, ai_downloads, commands, duplicates, editors,
    indexing_runner, on_this_day, register_previews, sequences, storage,
};

/// Per-file limit for the preview worker, including a half-size demosaic.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(120);
/// How often the interface is told to refresh while work is in progress.
const REFRESH_INTERVAL: Duration = Duration::from_millis(750);
const PREVIEW_SCHEME: &str = "mochi-preview";
/// Minimum time between facet index rebuilds while the library changes.
const FACET_REBUILD_INTERVAL: Duration = Duration::from_secs(2);
/// The AI runtime holds several GB of memory; stop it after this long idle.
const RUNTIME_IDLE: Duration = Duration::from_secs(10 * 60);

pub struct AppState {
    pub(crate) reads: ReadPool,
    pub(crate) writer: DatabaseWriter,
    pub(crate) facets: FacetIndex,
    pub(crate) inference: Arc<InferenceService>,
    /// Stops the AI runtime when Mochi quits.
    containment: Arc<ChildContainment>,
    pub(crate) monitor: Arc<RuntimeMonitor>,
    pub(crate) control: RunnerControl,
    pub(crate) waker: JobWaker,
    pub(crate) ai_paths: AiPaths,
    pub(crate) capabilities: Arc<OnceLock<PlatformCapabilities>>,
    pub(crate) downloads: Arc<crate::ai_downloads::DownloadControl>,
    pub(crate) storage: StorageFolders,
    pub(crate) storage_control: Arc<crate::storage::StorageControl>,
    pub(crate) legacy_folders: crate::legacy_folders::LegacyStatus,
    /// What a library import applied at this start did (ADR 0036).
    pub(crate) library_import: crate::library_import::ImportStatus,
    /// Bounds hashing; Settings changes it while jobs run.
    pub(crate) work_limiter: Arc<WorkLimiter>,
    pub(crate) hash_throughput: Arc<HashThroughput>,
    sources: SourceService,
    /// Offline reasons and re-attach candidates from the source monitor.
    availability: SourceAvailability,
    /// Folders chosen with Locate that hold none of the source's files,
    /// awaiting the user's confirmation. Kept here so the webview never
    /// supplies a path.
    pending_locations: Arc<Mutex<HashMap<Uuid, PathBuf>>>,
    cache: PreviewCache,
    shutdown: ShutdownTrigger,
    /// The scene pack's worker and setup (ADR 0029).
    pub(crate) scene: Arc<crate::scene_pack::ScenePack>,
    /// The animal pack's worker and setup (ADR 0029).
    pub(crate) animals: Arc<crate::animal_pack::AnimalPack>,
}

pub(crate) type CommandResult<T> = Result<T, String>;

/// Run a read on the blocking pool; errors become short, path-free messages.
pub(crate) async fn read<T, F>(state: &State<'_, AppState>, query: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mochi_db::PooledReader) -> Result<T, mochi_db::DbError> + Send + 'static,
{
    let reads = state.reads.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reader = reads.get().map_err(|_| "the library is busy".to_owned())?;
        query(&reader).map_err(|error| {
            tracing::warn!(%error, "library read failed");
            "could not read the library".to_owned()
        })
    })
    .await
    .map_err(|_| "the library read was interrupted".to_owned())?
}

pub(crate) fn parse_id(id: &str) -> CommandResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| "invalid identifier".to_owned())
}

fn dashboard(
    reader: &mochi_db::PooledReader,
    monitor: &RuntimeMonitor,
    throughput: &HashThroughput,
) -> Result<DashboardDto, mochi_db::DbError> {
    let dashboard = reader.dashboard()?;
    let folders = if dashboard.indexing.has_work() {
        let now = Instant::now();
        FolderHashingDto::active(reader.sources()?, |source| {
            throughput.throughput(source, now)
        })
    } else {
        Vec::new()
    };
    Ok(DashboardDto::new(
        dashboard,
        ai_commands::analysis_status(reader, monitor)?,
        folders,
    ))
}

#[tauri::command]
async fn get_dashboard(state: State<'_, AppState>) -> CommandResult<DashboardDto> {
    let (monitor, throughput) = (state.monitor.clone(), state.hash_throughput.clone());
    read(&state, move |reader| {
        dashboard(reader, &monitor, &throughput)
    })
    .await
}

#[tauri::command]
async fn list_sources(state: State<'_, AppState>) -> CommandResult<Vec<SourceDto>> {
    let availability = state.availability.clone();
    read(&state, move |reader| {
        Ok(reader
            .sources()?
            .into_iter()
            .map(|source| {
                let status = availability.status(source.id);
                SourceDto::new(source, status)
            })
            .collect())
    })
    .await
}

/// Tell the interface that folder availability or the library changed.
fn notify_sources_changed(app: &AppHandle, state: &AppState) {
    // Folders coming online or moving change the paths Lightroom is offered.
    crate::lightroom::spawn_group_index_refresh(state);
    if let Ok(reader) = state.reads.get() {
        if let Ok(dashboard) = dashboard(&reader, &state.monitor, &state.hash_throughput) {
            let _ = app.emit("library-changed", dashboard);
        }
    }
}

/// Point an offline folder at `root` and rescan it there.
async fn relocate_source(
    app: &AppHandle,
    state: &AppState,
    id: Uuid,
    root: &Path,
    force: bool,
) -> CommandResult<RelocateOutcomeDto> {
    match state.sources.relocate(id, root, force).await {
        Ok(found) => {
            state.pending_locations.lock().unwrap().remove(&id);
            notify_sources_changed(app, state);
            Ok(RelocateOutcomeDto::Relocated {
                matched: found.matched,
                sampled: found.sampled,
            })
        }
        Err(RelocateSourceError::NoMatchingFiles { sampled }) => {
            state
                .pending_locations
                .lock()
                .unwrap()
                .insert(id, root.to_path_buf());
            Ok(RelocateOutcomeDto::NeedsConfirmation {
                display_path: mochi_platform::display_path(root),
                sampled,
            })
        }
        Err(RelocateSourceError::Overlaps { .. }) => Err(
            "That folder is inside, or contains, another folder already in the library.".to_owned(),
        ),
        Err(RelocateSourceError::NotADirectory) => Err("Choose a folder, not a file.".to_owned()),
        Err(RelocateSourceError::Unavailable(_)) => Err("The folder cannot be opened.".to_owned()),
        Err(RelocateSourceError::Database(WriterError::Database(DbError::UnknownSource))) => {
            Err("This folder is no longer in the library.".to_owned())
        }
        Err(RelocateSourceError::Database(error)) => {
            tracing::warn!(%error, "could not relocate a source");
            Err("The library could not be updated.".to_owned())
        }
    }
}

/// Re-attach an offline folder where the source monitor found it after its
/// disk returned under another drive letter.
#[tauri::command]
async fn reattach_source(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<RelocateOutcomeDto> {
    let id = parse_id(&id)?;
    let Some(candidate) = state
        .availability
        .status(id)
        .and_then(|status| status.candidate)
    else {
        return Err("This folder has not been found on another drive.".to_owned());
    };
    relocate_source(&app, &state, id, &candidate, false).await
}

/// Ask for the new location of an offline folder in a native dialog and
/// point the folder there.
#[tauri::command]
async fn locate_source(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<RelocateOutcomeDto> {
    let id = parse_id(&id)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Locate the folder")
        .pick_folder(move |folder| {
            let _ = sender.send(folder);
        });
    let Some(folder) = receiver.await.ok().flatten() else {
        return Ok(RelocateOutcomeDto::Cancelled);
    };
    let path = folder
        .into_path()
        .map_err(|_| "the chosen folder is not a local path".to_owned())?;
    relocate_source(&app, &state, id, &path, false).await
}

/// Point a folder at the location chosen with Locate although none of its
/// files were found there.
#[tauri::command]
async fn confirm_locate_source(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<RelocateOutcomeDto> {
    let id = parse_id(&id)?;
    let Some(path) = state.pending_locations.lock().unwrap().remove(&id) else {
        return Err("Choose the folder's new location again.".to_owned());
    };
    relocate_source(&app, &state, id, &path, true).await
}

/// Ask for a folder in a native dialog and add it. The webview never
/// supplies or receives a path for this.
#[tauri::command]
async fn add_source(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Option<AddedSourceDto>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Add a photo folder")
        .pick_folder(move |folder| {
            let _ = sender.send(folder);
        });
    let Some(folder) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let path = folder
        .into_path()
        .map_err(|_| "the chosen folder is not a local path".to_owned())?;
    match state.sources.add_source(&path).await {
        Ok(added) => Ok(Some(AddedSourceDto {
            id: added.id.to_string(),
            created: added.created,
        })),
        Err(AddSourceError::Overlaps { .. }) => {
            Err("This folder is inside, or contains, a folder already in the library.".to_owned())
        }
        Err(AddSourceError::NotADirectory) => Err("Choose a folder, not a file.".to_owned()),
        Err(AddSourceError::Unavailable(_)) => Err("The folder cannot be opened.".to_owned()),
        Err(AddSourceError::Database(error)) => {
            tracing::warn!(%error, "could not add a source");
            Err("The library could not be updated.".to_owned())
        }
    }
}

#[tauri::command]
async fn rescan_source(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let id = parse_id(&id)?;
    state
        .sources
        .rescan(id)
        .await
        .map(|_| ())
        .map_err(|_| "could not schedule the scan".to_owned())
}

/// Rescan a folder, reusing each recorded hash whose file still has the
/// same relative path, size, and modification time (ADR 0036).
#[tauri::command]
async fn quick_rescan_source(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let id = parse_id(&id)?;
    state
        .sources
        .quick_rescan(id)
        .await
        .map(|_| ())
        .map_err(|_| "could not schedule the scan".to_owned())
}

/// Pause or resume scanning and hashing of one folder.
#[tauri::command]
async fn set_source_indexing_paused(
    state: State<'_, AppState>,
    id: String,
    paused: bool,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    match state
        .sources
        .set_indexing_paused(id, paused, &state.control)
        .await
    {
        Ok(()) => Ok(()),
        Err(WriterError::Database(DbError::UnknownSource)) => {
            Err("This folder is no longer in the library.".to_owned())
        }
        Err(error) => {
            tracing::warn!(%error, "could not change folder indexing");
            Err("The library could not be updated.".to_owned())
        }
    }
}

#[tauri::command]
async fn get_source_removal_impact(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<SourceRemovalImpactDto> {
    let id = parse_id(&id)?;
    let reads = state.reads.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reader = reads.get().map_err(|_| "The library is busy.".to_owned())?;
        match reader.source_removal_impact(id) {
            Ok(impact) => Ok(SourceRemovalImpactDto {
                file_copies: impact.file_copies,
                images_only_here: impact.images_only_here,
                images_also_elsewhere: impact.images_also_elsewhere,
                analyzed_only_here: impact.analyzed_only_here,
                in_groups_only_here: impact.in_groups_only_here,
                edited_only_here: impact.edited_only_here,
            }),
            Err(DbError::UnknownSource) => {
                Err("This folder is no longer in the library.".to_owned())
            }
            Err(_) => Err("Could not read the library.".to_owned()),
        }
    })
    .await
    .map_err(|_| "The library read was interrupted.".to_owned())?
}

#[tauri::command]
async fn remove_source(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    mode: String,
) -> CommandResult<RemovedSourceDto> {
    let id = parse_id(&id)?;
    let mode = match mode.as_str() {
        "deleteIndex" => SourceRemovalMode::DeleteIndex,
        "keepOrphans" => SourceRemovalMode::KeepOrphans,
        _ => return Err("Invalid folder removal mode.".to_owned()),
    };
    let removed = match state.sources.remove_source(id, mode).await {
        Ok(removed) => removed,
        Err(WriterError::Database(DbError::UnknownSource)) => {
            return Err("This folder is no longer in the library.".to_owned());
        }
        Err(error) => {
            tracing::warn!(%error, "could not remove source");
            return Err("The library could not be updated.".to_owned());
        }
    };
    let cache = state.cache.clone();
    let paths = removed.cache_paths;
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let root = cache.root().canonicalize().ok();
        for path in paths {
            if let Ok(path) = CacheRelativePath::parse(&path) {
                let resolved = cache.resolve(&path);
                if let (Some(root), Ok(target)) = (&root, resolved.canonicalize()) {
                    let expected = path
                        .segments()
                        .fold(root.clone(), |path, segment| path.join(segment));
                    if target == expected && target.is_file() {
                        let _ = std::fs::remove_file(target);
                    }
                }
            }
        }
    })
    .await;
    let result = RemovedSourceDto {
        removed_locations: removed.removed_locations,
        orphaned_images: removed.orphaned_images,
        deleted_images: removed.deleted_images,
    };
    if let Ok(reader) = state.reads.get() {
        if let Ok(dashboard) = dashboard(&reader, &state.monitor, &state.hash_throughput) {
            let _ = app.emit("library-changed", dashboard);
        }
    }
    Ok(result)
}

#[tauri::command]
async fn get_asset(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<Option<AssetDetailDto>> {
    let id = parse_id(&id)?;
    read(&state, move |reader| {
        Ok(reader.asset_detail(id)?.map(Into::into))
    })
    .await
}

/// Read once per launch; the interface keeps the built-in accent when a
/// field is `null`.
#[tauri::command]
fn get_system_accent() -> SystemAccentDto {
    SystemAccentDto::from_palette(mochi_platform::system_accent_palette().as_ref())
}

/// Serve `thumb/<asset>` or `preview/<asset>` from the cache. Only files
/// registered for that asset can be returned; the webview never names a path.
fn serve_preview(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let not_found = || {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .expect("static response is valid")
    };
    let decoded = path
        .trim_start_matches('/')
        .replace("%2F", "/")
        .replace("%2f", "/");
    let Some((kind, id)) = decoded.split_once('/') else {
        return not_found();
    };
    let (Ok(id), Some(state)) = (Uuid::parse_str(id), app.try_state::<AppState>()) else {
        return not_found();
    };
    let Ok(Ok(Some(PreviewRecord::Ready {
        preview, thumbnail, ..
    }))) = state.reads.get().map(|reader| reader.preview(id))
    else {
        return not_found();
    };
    let stored = match kind {
        "thumb" => thumbnail,
        "preview" => preview,
        _ => return not_found(),
    };
    let media_type = PreviewFormat::of_path(stored.path.as_str())
        .unwrap_or(PreviewFormat::Jpeg)
        .media_type();
    match std::fs::read(state.cache.resolve(&stored.path)) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, media_type)
            // Content-addressed by asset and generator; safe to cache.
            .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
            .body(bytes)
            .unwrap_or_else(|_| not_found()),
        Err(_) => not_found(),
    }
}

/// Emit `library-changed` while work is in progress or after it changes.
async fn refresh_loop(app: AppHandle) {
    let mut last = None;
    loop {
        tokio::time::sleep(REFRESH_INTERVAL).await;
        let Some(state) = app.try_state::<AppState>() else {
            continue;
        };
        let reads = state.reads.clone();
        let (monitor, throughput) = (state.monitor.clone(), state.hash_throughput.clone());
        let dashboard = tauri::async_runtime::spawn_blocking(move || {
            dashboard(&reads.get().ok()?, &monitor, &throughput).ok()
        })
        .await
        .ok()
        .flatten();
        let Some(dashboard) = dashboard else {
            continue;
        };
        if last.as_ref() != Some(&dashboard) {
            let _ = app.emit("library-changed", &dashboard);
            last = Some(dashboard);
        }
    }
}

/// Queue WebP conversions for every JPEG preview made before ADR 0011, in
/// batches so the writer stays responsive. Jobs are persisted and keyed, so
/// an interrupted pass resumes at the next start.
async fn queue_preview_conversions(writer: DatabaseWriter, waker: JobWaker) {
    const BATCH: u32 = 500;
    let mut queued = 0;
    loop {
        let now = SystemClock.now();
        match writer
            .call(move |db| db.enqueue_preview_conversions(BATCH, now))
            .await
        {
            Ok(Ok(0)) => break,
            Ok(Ok(count)) => {
                queued += count;
                waker.wake();
            }
            _ => {
                tracing::warn!("could not queue preview conversions");
                break;
            }
        }
    }
    if queued > 0 {
        tracing::info!(queued, "queued WebP conversions of older previews");
    }
}

/// Stop the idle AI runtime from its own thread: the check waits while an
/// image is being analyzed, which must not hold up async work.
fn spawn_idle_stop(inference: Arc<InferenceService>, monitor: Arc<RuntimeMonitor>) {
    let spawned = std::thread::Builder::new()
        .name("ai-idle-stop".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(60));
                if inference.stop_if_idle(RUNTIME_IDLE) {
                    monitor.set(mochi_inference::RuntimeStatus::Stopped);
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the idle AI runtime check");
    }
}

/// The preview worker ships beside the application executable.
fn worker_path() -> PathBuf {
    let name = format!("mochi-preview-worker{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|directory| directory.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Log to `<Logs>/mochi.log` (plan §2.3). `MOCHI_LOG` overrides the level.
/// Messages never include model output or arbitrary user paths at info level.
fn init_logging(paths: &NativePlatformPaths) {
    use tracing_subscriber::EnvFilter;
    if std::fs::create_dir_all(paths.logs_dir()).is_err() {
        return;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.logs_dir().join("mochi.log"))
    else {
        return;
    };
    let filter = EnvFilter::try_from_env("MOCHI_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
}

fn start(app: &AppHandle) -> Result<AppState, Box<dyn std::error::Error>> {
    let legacy = crate::legacy_folders::prepare(NativePlatformPaths::from_environment()?);
    let paths = legacy.paths.clone();
    init_logging(&paths);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Mochi starting");
    std::fs::create_dir_all(paths.data_dir())?;
    let database_path = paths.data_dir().join("library.sqlite");
    let library_import = crate::library_import::ImportStatus::default();
    let swapped = crate::library_import::swap_in_pending(paths.data_dir(), &library_import);
    let mut database = match (Database::open(&database_path), &swapped) {
        (Ok(database), _) => database,
        // The imported library does not open here: put the previous one back.
        (Err(error), Some(swapped)) => {
            tracing::error!(%error, "the imported library could not be opened; restoring");
            crate::library_import::restore(paths.data_dir(), swapped.backup());
            library_import.set_failed();
            Database::open(&database_path)?
        }
        (Err(error), None) => return Err(error.into()),
    };
    legacy.finish(&mut database);
    let legacy_folders = legacy.status;
    let storage = storage_folders(&database, &paths);
    std::fs::create_dir_all(&storage.cache.path)?;
    if let Some(swapped) = swapped
        && !library_import.has_failed()
    {
        swapped.finish(&mut database, &storage.cache.path, &library_import);
    }
    let hash_streams = database
        .settings()
        .map_or(None, |settings| settings.hash_streams);
    let (writer, _thread) = DatabaseWriter::spawn(database)?;
    let reads = ReadPool::open(&database_path, ReadPoolOptions::default())?;
    let ready = app.clone();
    let facets = FacetIndex::new(
        reads.clone(),
        writer.generation(),
        FACET_REBUILD_INTERVAL,
        move || {
            let _ = ready.emit("facets-ready", ());
        },
    );
    let cache = PreviewCache::new(storage.cache.path.clone());
    let ai_paths = AiPaths {
        cache_root: storage.cache.path.clone(),
        logs_dir: paths.logs_dir().to_path_buf(),
        models_dir: storage.models.path.clone(),
    };

    let concurrency = IndexingConcurrency::with_work_limits(crate::work_limits(hash_streams));
    let work_limiter = concurrency.work_limiter.clone();
    let hash_throughput = concurrency.hash_throughput.clone();
    let (mut runner, sources) = indexing_runner(
        writer.clone(),
        RunnerConfig::default(),
        Arc::new(SystemClock),
        concurrency,
    )?;
    let worker = worker_path();
    if !worker.is_file() {
        tracing::warn!("preview worker executable not found; previews will fail");
    }
    let generator = Arc::new(ProcessPreviewGenerator::new(
        WorkerCommand::new(worker),
        PREVIEW_TIMEOUT,
        crate::preview_workers(),
    ));
    register_previews(
        &mut runner,
        writer.clone(),
        cache.clone(),
        generator,
        work_limiter.clone(),
    )?;

    // `llama-server` children die with the application (plan §2.3,
    // ADR 0027). Runtimes a crash left running are stopped first.
    let containment = Arc::new(ChildContainment::new(&paths.logs_dir().join("children"))?);
    let left = containment.terminate_all();
    if left > 0 {
        tracing::info!(count = left, "stopped AI runtimes left by an earlier run");
    }
    let contain = containment.clone();
    let inference = Arc::new(InferenceService::new(Arc::new(move |child| {
        if let Err(error) = contain.contain(child) {
            tracing::warn!(%error, "could not contain the AI runtime");
        }
    })));
    let monitor = Arc::new(RuntimeMonitor::with_limiter(work_limiter.clone()));
    runner.register(
        JobKind::AiAnalysis,
        // One image at a time on the single inference worker (plan §7.4).
        1,
        Arc::new(AnalysisJobHandler::new(
            writer.clone(),
            cache.clone(),
            ai_paths.clone(),
            inference.clone(),
            monitor.clone(),
        )),
    )?;
    runner.register(
        JobKind::AiPlugin,
        // Shares the single runtime; requests are serialized by the service.
        1,
        Arc::new(PluginJobHandler::new(
            writer.clone(),
            cache.clone(),
            ai_paths.clone(),
            inference.clone(),
            monitor.clone(),
        )),
    )?;
    // Rebuilds projections that rules and switches mark dirty (plan §6.5).
    runner.register(
        JobKind::SearchProjection,
        1,
        Arc::new(crate::ProjectionJobHandler::new(writer.clone())),
    )?;
    // The scene pack (ADR 0029): its jobs always have a handler, whose
    // embedder stays empty until the installed pack passes its self-test.
    let scene = Arc::new(crate::scene_pack::ScenePack::new(
        ai_paths.models_dir.clone(),
        ai_paths.cache_root.clone(),
    ));
    runner.register(
        JobKind::VisionEmbedding,
        // One worker process; ONNX Runtime parallelizes inside it.
        1,
        Arc::new(crate::VisionEmbeddingJobHandler::new(
            writer.clone(),
            cache.clone(),
            scene.embedder(),
        )),
    )?;
    let animals = Arc::new(crate::animal_pack::AnimalPack::new(
        ai_paths.models_dir.clone(),
        ai_paths.cache_root.clone(),
    ));
    runner.register(
        JobKind::AnimalDetection,
        1,
        Arc::new(crate::animal_pack::AnimalJobHandler::new(
            writer.clone(),
            cache.clone(),
            animals.detector(),
        )),
    )?;
    let cancel_writer = writer.clone();
    runner.set_cancel_callback(move |claim, now| {
        let writer = cancel_writer.clone();
        async move {
            matches!(
                writer
                    .call(move |db| db.cancel_claimed_job(&claim, now))
                    .await,
                Ok(Ok(true))
            )
        }
    });
    let control = runner.control();
    let waker = runner.waker();
    // A drain cut short by a crash or quit leaves assets dirty.
    if !matches!(
        writer.call_blocking(|db| db.resume_projection()),
        Ok(Ok(()))
    ) {
        tracing::warn!("could not resume the search index rebuild");
    }
    start_scene_pack(&writer, &scene, &animals, &waker);
    let paused = writer
        .call_blocking(|db| db.settings())
        .ok()
        .and_then(Result::ok)
        .is_some_and(|settings| settings.analysis_paused);
    for kind in AI_JOB_KINDS {
        control.set_kind_paused(kind, paused || storage.cache.unavailable);
    }
    if storage.cache.unavailable {
        // Never scatter previews into the default while the chosen cache is away.
        control.set_kind_paused(JobKind::PreviewGeneration, true);
        control.set_kind_paused(JobKind::PreviewConversion, true);
    }

    // Mark disconnected folders offline before any queued hash can reach
    // for them, then keep checking while the application runs.
    let availability = SourceAvailability::default();
    let source_monitor = SourceMonitor::new(
        writer.clone(),
        sources.clone(),
        control.clone(),
        availability.clone(),
    );
    tauri::async_runtime::block_on(source_monitor.check());

    let (shutdown, signal) = shutdown_channel();
    tauri::async_runtime::spawn(runner.run(signal));
    tauri::async_runtime::spawn(queue_preview_conversions(writer.clone(), waker.clone()));
    tauri::async_runtime::spawn(refresh_loop(app.clone()));
    let changed = app.clone();
    tauri::async_runtime::spawn(source_monitor.run(move || {
        if let Some(state) = changed.try_state::<AppState>() {
            notify_sources_changed(&changed, &state);
        }
    }));
    spawn_idle_stop(inference.clone(), monitor.clone());
    Ok(AppState {
        reads,
        writer,
        facets,
        inference,
        containment,
        monitor,
        control,
        waker,
        ai_paths,
        capabilities: Arc::new(OnceLock::new()),
        downloads: Arc::default(),
        storage,
        storage_control: Arc::default(),
        work_limiter,
        hash_throughput,
        legacy_folders,
        library_import,
        sources,
        availability,
        pending_locations: Arc::default(),
        cache,
        shutdown,
        scene,
        animals,
    })
}

/// Check the installed scene pack and start its worker, off the startup
/// path: hashing its runtime and the self-test take a moment. Debug builds
/// may instead use the files named by `MOCHI_DEV_VISION_RUNTIME` and
/// `MOCHI_DEV_VISION_MODEL`, which also turn the pack on and queue every
/// image.
fn start_scene_pack(
    writer: &DatabaseWriter,
    scene: &Arc<crate::scene_pack::ScenePack>,
    animals: &Arc<crate::animal_pack::AnimalPack>,
    waker: &JobWaker,
) {
    let (writer, scene, animals, waker) = (
        writer.clone(),
        scene.clone(),
        animals.clone(),
        waker.clone(),
    );
    let spawned = std::thread::Builder::new()
        .name("scene-pack-start".to_owned())
        .spawn(move || {
            #[cfg(debug_assertions)]
            if let Some((runtime, model)) = crate::vision::dev_scene_pack() {
                if let Err(message) = scene.start(&runtime, &model) {
                    tracing::warn!(%message, "development scene pack failed its self-test");
                    return;
                }
                let queued = writer.call_blocking(|db| {
                    db.set_scene_pack_enabled(true)?;
                    db.queue_missing_embeddings(crate::SCENE_MODEL, mochi_db::JobOrigin::Automatic)
                });
                match queued {
                    Ok(Ok(queued)) => tracing::info!(queued, "development scene pack enabled"),
                    _ => tracing::warn!("could not queue scene embeddings"),
                }
                waker.wake();
                return;
            }
            match writer.call_blocking(|db| db.scene_pack_installation()) {
                Ok(Ok(Some(installation))) => match scene.activate(&installation) {
                    Ok(()) => {
                        tracing::info!("scene pack ready");
                        waker.wake();
                    }
                    Err(message) => tracing::warn!(%message, "scene pack check failed"),
                },
                Ok(Ok(None)) => {}
                _ => tracing::warn!("could not read the scene pack installation"),
            }
            // The animal pack runs on the scene pack's runtime.
            let Some(library) = scene.runtime_library() else {
                return;
            };
            match writer.call_blocking(|db| db.animal_pack_installation()) {
                Ok(Ok(Some(installation))) => match animals.activate(&installation, &library) {
                    Ok(()) => {
                        tracing::info!("animal pack ready");
                        waker.wake();
                    }
                    Err(message) => tracing::warn!(%message, "animal pack check failed"),
                },
                Ok(Ok(None)) => {}
                _ => tracing::warn!("could not read the animal pack installation"),
            }
        });
    if spawned.is_err() {
        tracing::warn!("could not start the scene pack check");
    }
}

/// The cache and models folders chosen in Settings, or the platform
/// defaults. A chosen folder that is missing, such as one on a disconnected
/// drive, is reported and the default is used for this launch.
fn storage_folders(database: &Database, paths: &NativePlatformPaths) -> StorageFolders {
    let chosen = |kind| {
        let key = database.storage_location(kind).ok().flatten()?;
        mochi_platform::path_from_key(&key).ok()
    };
    let folders = StorageFolders {
        data_dir: paths.data_dir().to_path_buf(),
        cache: Folder::resolve(
            chosen(mochi_db::StorageKind::Cache),
            paths.cache_dir().to_path_buf(),
        ),
        models: Folder::resolve(
            chosen(mochi_db::StorageKind::Models),
            paths.data_dir().join("models"),
        ),
    };
    if folders.cache.unavailable || folders.models.unavailable {
        tracing::warn!(
            cache = folders.cache.unavailable,
            models = folders.models.unavailable,
            "a chosen folder is unavailable; using the default"
        );
    }
    folders
}

/// Build and run the application until its last window closes.
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol(PREVIEW_SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            let path = request.uri().path().to_owned();
            // SQLite and file reads stay off the webview thread.
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(serve_preview(&app, &path));
            });
        })
        .setup(|app| {
            let state = start(app.handle())?;
            crate::lightroom::spawn_group_index_refresh(&state);
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_dashboard,
            list_sources,
            add_source,
            reattach_source,
            locate_source,
            confirm_locate_source,
            rescan_source,
            quick_rescan_source,
            set_source_indexing_paused,
            get_source_removal_impact,
            remove_source,
            get_asset,
            get_system_accent,
            crate::legacy_folders::get_legacy_folders,
            crate::library_import::import_library,
            crate::library_import::cancel_library_import,
            crate::library_import::restart_for_library_import,
            crate::library_import::take_library_import,
            crate::legacy_folders::rename_legacy_folders,
            commands::list_assets,
            commands::get_library_facets,
            commands::list_keywords,
            commands::list_groups,
            commands::get_group,
            commands::list_group_assets,
            commands::create_group,
            commands::rename_group,
            commands::delete_group,
            commands::add_to_group,
            commands::remove_from_group,
            commands::set_group_tags,
            duplicates::list_duplicates,
            sequences::list_sequences,
            sequences::get_sequence,
            sequences::list_assets_by_id,
            on_this_day::on_this_day,
            editors::get_pixel_editors,
            editors::open_assets_in_editor,
            commands::list_jobs,
            ai_commands::get_settings,
            crate::about::open_support_page,
            ai_commands::update_settings,
            ai_commands::get_hashing_settings,
            ai_commands::set_hash_streams,
            ai_commands::get_system_capabilities,
            ai_commands::list_model_profiles,
            ai_commands::activate_model,
            ai_commands::locate_ai_files,
            ai_commands::analyze_assets,
            ai_commands::pause_analysis,
            ai_commands::resume_analysis,
            ai_commands::cancel_analysis,
            ai_commands::list_analysis_plugins,
            ai_commands::set_analysis_plugin_enabled,
            ai_commands::run_analysis_plugin,
            ai_downloads::get_download_plan,
            ai_downloads::get_download_status,
            ai_downloads::start_ai_download,
            ai_downloads::cancel_ai_download,
            crate::scene_pack::get_scene_pack,
            crate::scene_pack::get_scene_pack_plan,
            crate::scene_pack::get_scene_pack_install_status,
            crate::scene_pack::start_scene_pack_install,
            crate::scene_pack::cancel_scene_pack_install,
            crate::scene_pack::set_scene_pack_enabled,
            crate::scene_pack::run_scene_pack,
            crate::scene_pack::remove_scene_pack,
            crate::animal_pack::get_animal_pack,
            crate::animal_pack::get_animal_pack_plan,
            crate::animal_pack::get_animal_pack_install_status,
            crate::animal_pack::start_animal_pack_install,
            crate::animal_pack::cancel_animal_pack_install,
            crate::animal_pack::set_animal_pack_enabled,
            crate::animal_pack::run_animal_pack,
            crate::animal_pack::remove_animal_pack,
            storage::get_storage,
            storage::plan_storage_move,
            storage::start_storage_move,
            storage::cancel_storage_move,
            storage::export_database,
            crate::lightroom::get_lightroom_plugin,
            crate::lightroom::install_lightroom_plugin,
            crate::lightroom::remove_lightroom_plugin,
            crate::lightroom::open_group_in_lightroom,
            crate::lightroom::open_assets_in_lightroom,
            crate::lightcraft::get_lightcraft,
            crate::lightcraft::open_group_in_lightcraft,
            crate::lightcraft::open_assets_in_lightcraft,
            crate::lightcraft::cancel_lightcraft_handoff,
            crate::lightroom::use_found_lightroom_wine,
            crate::lightroom::choose_lightroom_wine_prefix,
            crate::lightroom::forget_lightroom_wine
        ])
        .build(tauri::generate_context!())
        .expect("the Mochi application could not start");
    app.run(|handle, event| {
        if !matches!(event, tauri::RunEvent::Exit) {
            return;
        }
        if let Some(state) = handle.try_state::<AppState>() {
            // Running jobs stop and are released for the next launch.
            state.shutdown.shutdown();
            // The process exits without dropping the runtime, so stop it
            // here; an analysis in progress is retried next launch.
            state.containment.terminate_all();
        }
    });
}
