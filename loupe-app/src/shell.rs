//! The Tauri shell: application state, commands, the preview protocol, and
//! refresh events. SQLite stays authoritative; events only tell the
//! interface to re-read.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use loupe_cache::PreviewCache;
use loupe_core::PlatformPaths;
use loupe_db::{Database, DatabaseWriter, PreviewRecord, ReadPool, ReadPoolOptions};
use loupe_jobs::{RunnerConfig, ShutdownTrigger, SystemClock, shutdown_channel};
use loupe_platform::NativePlatformPaths;
use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::ipc::{AddedSourceDto, AssetDetailDto, DashboardDto, SearchAssetPageDto, SourceDto};
use crate::{
    AddSourceError, IndexingConcurrency, ProcessPreviewGenerator, SourceService, WorkerCommand,
    commands, indexing_runner, register_previews,
};

/// Per-file limit for the preview worker, including a half-size demosaic.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(120);
/// How often the interface is told to refresh while work is in progress.
const REFRESH_INTERVAL: Duration = Duration::from_millis(750);
const PREVIEW_SCHEME: &str = "loupe-preview";

pub struct AppState {
    pub(crate) reads: ReadPool,
    pub(crate) writer: DatabaseWriter,
    sources: SourceService,
    cache: PreviewCache,
    shutdown: ShutdownTrigger,
}

pub(crate) type CommandResult<T> = Result<T, String>;

/// Run a read on the blocking pool; errors become short, path-free messages.
pub(crate) async fn read<T, F>(state: &State<'_, AppState>, query: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&loupe_db::PooledReader) -> Result<T, loupe_db::DbError> + Send + 'static,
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

#[tauri::command]
async fn get_dashboard(state: State<'_, AppState>) -> CommandResult<DashboardDto> {
    read(&state, |reader| reader.dashboard().map(Into::into)).await
}

#[tauri::command]
async fn list_sources(state: State<'_, AppState>) -> CommandResult<Vec<SourceDto>> {
    read(&state, |reader| {
        Ok(reader.sources()?.into_iter().map(Into::into).collect())
    })
    .await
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

#[tauri::command]
async fn search_assets(
    state: State<'_, AppState>,
    query: String,
    after: Option<i64>,
    limit: u32,
) -> CommandResult<SearchAssetPageDto> {
    if query.len() > 512 || after.is_some_and(|cursor| cursor < 0) {
        return Err("invalid search request".to_owned());
    }
    read(&state, move |reader| {
        reader.search_assets(&query, after, limit).map(Into::into)
    })
    .await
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
    match std::fs::read(state.cache.resolve(&stored.path)) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/jpeg")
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
        let dashboard = tauri::async_runtime::spawn_blocking(move || {
            reads.get().ok()?.dashboard().ok().map(DashboardDto::from)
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

/// The preview worker ships beside the application executable.
fn worker_path() -> PathBuf {
    let name = format!("loupe-preview-worker{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|directory| directory.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Log to `<Logs>/loupe.log` (plan §2.3). `LOUPE_LOG` overrides the level.
/// Messages never include model output or arbitrary user paths at info level.
fn init_logging(paths: &NativePlatformPaths) {
    use tracing_subscriber::EnvFilter;
    if std::fs::create_dir_all(paths.logs_dir()).is_err() {
        return;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.logs_dir().join("loupe.log"))
    else {
        return;
    };
    let filter = EnvFilter::try_from_env("LOUPE_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
}

fn start(app: &AppHandle) -> Result<AppState, Box<dyn std::error::Error>> {
    let paths = NativePlatformPaths::from_environment()?;
    init_logging(&paths);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Loupe starting");
    std::fs::create_dir_all(paths.data_dir())?;
    std::fs::create_dir_all(paths.cache_dir())?;
    let database_path = paths.data_dir().join("library.sqlite");
    let (writer, _thread) = DatabaseWriter::spawn(Database::open(&database_path)?)?;
    let reads = ReadPool::open(&database_path, ReadPoolOptions::default())?;
    let cache = PreviewCache::new(paths.cache_dir().to_path_buf());

    let (mut runner, sources) = indexing_runner(
        writer.clone(),
        RunnerConfig::default(),
        Arc::new(SystemClock),
        IndexingConcurrency::default(),
    )?;
    let worker = worker_path();
    if !worker.is_file() {
        tracing::warn!("preview worker executable not found; previews will fail");
    }
    let generator = Arc::new(ProcessPreviewGenerator::new(
        WorkerCommand::new(worker),
        PREVIEW_TIMEOUT,
        crate::PREVIEW_WORKERS,
    ));
    register_previews(&mut runner, writer.clone(), cache.clone(), generator)?;
    let (shutdown, signal) = shutdown_channel();
    tauri::async_runtime::spawn(runner.run(signal));
    tauri::async_runtime::spawn(refresh_loop(app.clone()));
    Ok(AppState {
        reads,
        writer,
        sources,
        cache,
        shutdown,
    })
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
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_dashboard,
            list_sources,
            add_source,
            rescan_source,
            search_assets,
            get_asset,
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
            commands::list_jobs
        ])
        .build(tauri::generate_context!())
        .expect("the Loupe application could not start");
    app.run(|handle, event| {
        if !matches!(event, tauri::RunEvent::Exit) {
            return;
        }
        if let Some(state) = handle.try_state::<AppState>() {
            // Running jobs stop and are released for the next launch.
            state.shutdown.shutdown();
        }
    });
}
