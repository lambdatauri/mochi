//! Where Mochi keeps its cache and the models it downloads, moving either
//! folder, and exporting the library database (plan §5.2, ADR 0010).
//!
//! A move copies every file, compares each copy byte for byte with its
//! original, switches the setting in SQLite, optionally removes the files it
//! copied from the old folder, and restarts Mochi so every component opens
//! the new folder. Until the switch the old folder stays authoritative, so a
//! failed or interrupted move loses nothing.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use mochi_core::JobKind;
use mochi_db::{MovedModelProfile, StorageKind};
use mochi_platform::{
    CaseSensitivity, display_path, is_within, path_from_key, path_key, roots_overlap,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use thiserror::Error;
use uuid::Uuid;

use crate::analysis::AI_JOB_KINDS;
use crate::ipc::{
    ExportedDatabaseDto, StorageDto, StorageFolderDto, StorageMovePlanDto, StorageMoveStatusDto,
};
use crate::shell::{AppState, CommandResult, read};

const PROGRESS_EVENT: &str = "storage-move-progress";
/// Progress events are sent at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// How often a move checks whether the current preview or image finished.
const IDLE_POLL: Duration = Duration::from_millis(500);
const COMPARE_BUFFER: usize = 1 << 20;

/// The folders this launch uses.
#[derive(Clone, Debug)]
pub struct StorageFolders {
    pub data_dir: PathBuf,
    pub cache: Folder,
    pub models: Folder,
}

#[derive(Clone, Debug)]
pub struct Folder {
    /// The folder in use.
    pub path: PathBuf,
    pub default: PathBuf,
    /// A chosen folder was missing at startup, so `path` is the default.
    pub unavailable: bool,
}

impl Folder {
    /// Use the chosen folder when it exists; otherwise the default.
    #[must_use]
    pub fn resolve(chosen: Option<PathBuf>, default: PathBuf) -> Self {
        match chosen {
            Some(path) if path.is_dir() => Self {
                path,
                default,
                unavailable: false,
            },
            Some(_) => Self {
                path: default.clone(),
                default,
                unavailable: true,
            },
            None => Self {
                path: default.clone(),
                default,
                unavailable: false,
            },
        }
    }
}

/// The approved-for-review move and the one move that may run at a time.
#[derive(Default)]
pub struct StorageControl {
    pending: Mutex<Option<PendingMove>>,
    status: Mutex<Option<StorageMoveStatusDto>>,
    cancel: AtomicBool,
}

#[derive(Clone, Debug)]
struct PendingMove {
    id: Uuid,
    kind: StorageKind,
    from: PathBuf,
    to: PathBuf,
    files: Vec<(PathBuf, u64)>,
}

impl StorageControl {
    fn status(&self) -> Option<StorageMoveStatusDto> {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, status: StorageMoveStatusDto) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Some(status);
    }

    /// Whether a move is running, so downloads and other moves wait.
    pub fn running(&self) -> bool {
        self.status().is_some_and(|status| status.running)
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum TargetError {
    #[error("Mochi already uses this folder.")]
    Current,
    #[error("Choose a folder that is not inside, and does not contain, the current folder.")]
    OverlapsCurrent,
    #[error("Choose a folder outside your photo folders.")]
    InsideSource,
    #[error("Choose a folder other than Mochi's data folder or one that contains it.")]
    DataFolder,
    #[error("Choose a folder that does not hold Mochi's other files.")]
    OverlapsOther,
    #[error("Choose an empty folder.")]
    NotEmpty,
    #[error("The folder cannot be opened.")]
    Unavailable,
    #[error("The folder's drive does not have enough free space.")]
    NotEnoughSpace,
}

/// Why `target` cannot receive the folder now at `current`, or the warnings
/// to show when it can. Every path is canonical (see [`canonical`]), and
/// comparison follows the platform's case rules.
pub fn check_target(
    target: &Path,
    current: &Path,
    other: &Path,
    data_dir: &Path,
    sources: &[PathBuf],
    case: CaseSensitivity,
) -> Result<Vec<String>, TargetError> {
    let within = |path: &Path, ancestor: &Path| is_within(path, ancestor, case);
    if within(target, current) && within(current, target) {
        return Err(TargetError::Current);
    }
    if roots_overlap(target, current, case) {
        return Err(TargetError::OverlapsCurrent);
    }
    // Inside the data folder is fine; the default models folder lives there.
    if within(data_dir, target) {
        return Err(TargetError::DataFolder);
    }
    if roots_overlap(target, other, case) {
        return Err(TargetError::OverlapsOther);
    }
    if sources
        .iter()
        .any(|source| roots_overlap(target, source, case))
    {
        return Err(TargetError::InsideSource);
    }
    match fs::read_dir(target) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(TargetError::NotEmpty);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(TargetError::Unavailable),
    }
    let mut warnings = Vec::new();
    if within(target, &canonical(&std::env::temp_dir())) {
        warnings.push("This is a temporary folder. Your system may delete files in it.".to_owned());
    }
    Ok(warnings)
}

/// `path` with its longest existing ancestor canonicalized, so folders that
/// do not exist yet compare like the canonical source roots.
#[must_use]
pub fn canonical(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(resolved) = fs::canonicalize(existing) {
            return missing
                .iter()
                .rev()
                .fold(resolved, |resolved, name| resolved.join(name));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_owned());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

#[derive(Debug, Error)]
pub enum MoveError {
    #[error("{0} is a link, which Mochi does not move")]
    Link(PathBuf),
    #[error("the copy of {0} does not match the original")]
    Mismatch(PathBuf),
    #[error("the move was cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Every regular file under `root`, relative to it, with its size. Links are
/// refused rather than followed.
pub fn list_files(root: &Path) -> Result<Vec<(PathBuf, u64)>, MoveError> {
    let mut files = Vec::new();
    if !root.exists() {
        return Ok(files);
    }
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(root.join(&relative))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = relative.join(entry.file_name());
            if kind.is_symlink() {
                return Err(MoveError::Link(path));
            } else if kind.is_dir() {
                pending.push(path);
            } else {
                files.push((path, entry.metadata()?.len()));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Copy `files` from `from` into `to` and compare every copy with its
/// original. Returns the files written, so a failed move can remove them.
pub fn copy_verified(
    from: &Path,
    to: &Path,
    files: &[(PathBuf, u64)],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    written: &mut Vec<PathBuf>,
) -> Result<(), MoveError> {
    fs::create_dir_all(to)?;
    let mut done = 0;
    for (relative, size) in files {
        if cancel.load(Ordering::SeqCst) {
            return Err(MoveError::Cancelled);
        }
        let (source, destination) = (from.join(relative), to.join(relative));
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        if destination.exists() {
            // The target was empty when checked; never overwrite a newcomer.
            return Err(MoveError::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
        }
        written.push(relative.clone());
        fs::copy(&source, &destination)?;
        if !same_contents(&source, &destination)? {
            return Err(MoveError::Mismatch(relative.clone()));
        }
        done += size;
        progress(done);
    }
    Ok(())
}

fn same_contents(first: &Path, second: &Path) -> io::Result<bool> {
    if fs::metadata(first)?.len() != fs::metadata(second)?.len() {
        return Ok(false);
    }
    let (mut first, mut second) = (fs::File::open(first)?, fs::File::open(second)?);
    let (mut left, mut right) = (vec![0; COMPARE_BUFFER], vec![0; COMPARE_BUFFER]);
    loop {
        let read = first.read(&mut left)?;
        if read == 0 {
            return Ok(second.read(&mut right[..1])? == 0);
        }
        second.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

/// Remove exactly `files` under `root`, then the folders they leave empty.
/// Nothing else in `root` is touched; failures are logged, not fatal.
pub fn remove_files(root: &Path, files: &[PathBuf]) {
    let mut folders = Vec::new();
    for relative in files {
        if let Err(error) = fs::remove_file(root.join(relative)) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, "could not remove a moved file");
            }
        }
        let mut parent = relative.parent();
        while let Some(folder) = parent.filter(|folder| !folder.as_os_str().is_empty()) {
            folders.push(folder.to_path_buf());
            parent = folder.parent();
        }
    }
    folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
    folders.dedup();
    for folder in folders {
        // Fails harmlessly when something else still lives there.
        let _ = fs::remove_dir(root.join(folder));
    }
}

fn kind_name(kind: StorageKind) -> &'static str {
    match kind {
        StorageKind::Cache => "cache",
        StorageKind::Models => "models",
    }
}

fn parse_kind(kind: &str) -> CommandResult<StorageKind> {
    match kind {
        "cache" => Ok(StorageKind::Cache),
        "models" => Ok(StorageKind::Models),
        _ => Err("unknown folder".to_owned()),
    }
}

fn folder_dto(kind: StorageKind, folder: &Folder) -> StorageFolderDto {
    StorageFolderDto {
        kind: kind_name(kind).to_owned(),
        path: display_path(&folder.path),
        default_path: display_path(&folder.default),
        // A chosen folder is stored canonical; the default may not be.
        is_default: folder.path == folder.default
            || canonical(&folder.path) == canonical(&folder.default),
        unavailable: folder.unavailable,
    }
}

/// The folders in use and any move in progress.
#[tauri::command]
pub async fn get_storage(state: State<'_, AppState>) -> CommandResult<StorageDto> {
    let folders = &state.storage;
    Ok(StorageDto {
        data_folder: display_path(&folders.data_dir),
        cache: folder_dto(StorageKind::Cache, &folders.cache),
        models: folder_dto(StorageKind::Models, &folders.models),
        moving: state.storage_control.status(),
    })
}

/// Ask for the new folder (or take the default) and describe the move for
/// approval. The webview never supplies a path; it gets back an id.
#[tauri::command]
pub async fn plan_storage_move(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    use_default: bool,
) -> CommandResult<Option<StorageMovePlanDto>> {
    let kind = parse_kind(&kind)?;
    let (current, other) = match kind {
        StorageKind::Cache => (&state.storage.cache, &state.storage.models),
        StorageKind::Models => (&state.storage.models, &state.storage.cache),
    };
    if current.unavailable {
        return Err(
            "The chosen folder is unavailable. Reconnect its drive and restart Mochi \
                    before moving it."
                .to_owned(),
        );
    }
    let target = if use_default {
        current.default.clone()
    } else {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        app.dialog()
            .file()
            .set_title(match kind {
                StorageKind::Cache => "Choose a new cache folder",
                StorageKind::Models => "Choose a new folder for AI models",
            })
            .pick_folder(move |folder| {
                let _ = sender.send(folder);
            });
        let Some(folder) = receiver.await.ok().flatten() else {
            return Ok(None);
        };
        folder
            .into_path()
            .map_err(|_| "the chosen folder is not a local path".to_owned())?
    };
    let sources = state
        .writer
        .call(|db| db.list_sources())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| "could not read the library".to_owned())?;
    let sources: Vec<PathBuf> = sources
        .iter()
        .filter_map(|source| path_from_key(&source.path_key).ok())
        .collect();
    let (from, other, data_dir) = (
        current.path.clone(),
        other.path.clone(),
        state.storage.data_dir.clone(),
    );
    let planned = tauri::async_runtime::spawn_blocking(move || {
        let target = canonical(&target);
        let warnings = check_target(
            &target,
            &canonical(&from),
            &canonical(&other),
            &canonical(&data_dir),
            &sources,
            CaseSensitivity::assumed_for_host(),
        )
        .map_err(|error| error.to_string())?;
        let files = list_files(&from).map_err(|error| match error {
            MoveError::Link(_) => {
                "The folder contains links, which Mochi does not move.".to_owned()
            }
            _ => "The current folder could not be read.".to_owned(),
        })?;
        let total: u64 = files.iter().map(|(_, size)| size).sum();
        let space_at = target.ancestors().find(|folder| folder.exists());
        let free = space_at.and_then(mochi_platform::available_space);
        if free.is_some_and(|free| free < total) {
            return Err(TargetError::NotEnoughSpace.to_string());
        }
        Ok::<_, String>((target, from, files, total, free, warnings))
    })
    .await
    .map_err(|_| "the folder could not be checked".to_owned())??;
    let (to, from, files, total, free, warnings) = planned;
    let pending = PendingMove {
        id: Uuid::new_v4(),
        kind,
        from: from.clone(),
        to: to.clone(),
        files,
    };
    let dto = StorageMovePlanDto {
        id: pending.id.to_string(),
        kind: kind_name(kind).to_owned(),
        from: display_path(&from),
        to: display_path(&to),
        total_bytes: total,
        file_count: pending.files.len() as u64,
        free_bytes: free,
        warnings,
    };
    *state
        .storage_control
        .pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(pending);
    Ok(Some(dto))
}

/// Start the approved move. Mochi restarts when it succeeds.
#[tauri::command]
pub async fn start_storage_move(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    remove_old: bool,
) -> CommandResult<()> {
    let pending = state
        .storage_control
        .pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .filter(|pending| pending.id.to_string() == id)
        .ok_or_else(|| "Choose the folder again.".to_owned())?;
    if state.downloads.running() {
        return Err("Wait for the AI download to finish first.".to_owned());
    }
    if state.storage_control.running() {
        return Err("A folder is already being moved.".to_owned());
    }
    state.storage_control.cancel.store(false, Ordering::SeqCst);
    let status = StorageMoveStatusDto {
        running: true,
        kind: kind_name(pending.kind).to_owned(),
        stage: "waiting".to_owned(),
        done_bytes: 0,
        total_bytes: pending.files.iter().map(|(_, size)| size).sum(),
        message: None,
    };
    state.storage_control.set(status.clone());
    let _ = app.emit(PROGRESS_EVENT, &status);
    tauri::async_runtime::spawn(run_move(app.clone(), pending, remove_old, status));
    Ok(())
}

#[tauri::command]
pub async fn cancel_storage_move(state: State<'_, AppState>) -> CommandResult<()> {
    state.storage_control.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

fn paused_kinds(kind: StorageKind) -> &'static [JobKind] {
    match kind {
        // Previews are written to, and runtimes run from, the cache.
        StorageKind::Cache => &[
            JobKind::PreviewGeneration,
            JobKind::PreviewConversion,
            JobKind::AiAnalysis,
            JobKind::AiPlugin,
            JobKind::VisionEmbedding,
            JobKind::AnimalDetection,
        ],
        StorageKind::Models => &[
            JobKind::AiAnalysis,
            JobKind::AiPlugin,
            JobKind::VisionEmbedding,
            JobKind::AnimalDetection,
        ],
    }
}

async fn run_move(
    app: AppHandle,
    pending: PendingMove,
    remove_old: bool,
    mut status: StorageMoveStatusDto,
) {
    let state = app.state::<AppState>();
    for kind in paused_kinds(pending.kind) {
        state.control.set_kind_paused(*kind, true);
    }
    let result = move_folder(&app, &state, &pending, remove_old, &mut status).await;
    match result {
        Ok(()) => {
            status.stage = "restarting".to_owned();
            state.storage_control.set(status.clone());
            let _ = app.emit(PROGRESS_EVENT, &status);
            tracing::info!(folder = kind_name(pending.kind), "folder moved; restarting");
            app.request_restart();
        }
        Err(message) => {
            let analysis_paused = read(&state, |reader| reader.settings())
                .await
                .map(|settings| settings.analysis_paused)
                .unwrap_or(false);
            for kind in paused_kinds(pending.kind) {
                state
                    .control
                    .set_kind_paused(*kind, AI_JOB_KINDS.contains(kind) && analysis_paused);
            }
            state.waker.wake();
            status.running = false;
            status.stage = "failed".to_owned();
            status.message = Some(message);
            state.storage_control.set(status.clone());
            let _ = app.emit(PROGRESS_EVENT, &status);
        }
    }
}

/// Everything up to the restart. Returns a user-facing message on failure,
/// after removing whatever it copied into the new folder.
async fn move_folder(
    app: &AppHandle,
    state: &State<'_, AppState>,
    pending: &PendingMove,
    remove_old: bool,
    status: &mut StorageMoveStatusDto,
) -> Result<(), String> {
    // The image or preview in progress finishes first.
    loop {
        if state.storage_control.cancel.load(Ordering::SeqCst) {
            return Err("The move was cancelled.".to_owned());
        }
        let monitor = state.monitor.clone();
        let busy = read(state, move |reader| {
            let dashboard = reader.dashboard()?;
            let analysis = crate::ai_commands::analysis_status(reader, &monitor)?;
            Ok(dashboard.previews.running + dashboard.conversions.running + analysis.running)
        })
        .await?;
        if busy == 0 {
            break;
        }
        tokio::time::sleep(IDLE_POLL).await;
    }
    state.inference.stop();
    state.monitor.set(mochi_inference::RuntimeStatus::Stopped);

    status.stage = "copying".to_owned();
    let (events, copying) = (app.clone(), status.clone());
    let copy = pending.clone();
    let control = app.state::<AppState>().storage_control.clone();
    let copied = tauri::async_runtime::spawn_blocking(move || {
        let mut written = Vec::new();
        let mut last = Instant::now();
        let mut progress = |done: u64| {
            if last.elapsed() >= PROGRESS_INTERVAL {
                last = Instant::now();
                let status = StorageMoveStatusDto {
                    done_bytes: done,
                    ..copying.clone()
                };
                control.set(status.clone());
                let _ = events.emit(PROGRESS_EVENT, &status);
            }
        };
        let result = copy_verified(
            &copy.from,
            &copy.to,
            &copy.files,
            &control.cancel,
            &mut progress,
            &mut written,
        );
        if result.is_err() {
            remove_files(&copy.to, &written);
        }
        result
    })
    .await
    .map_err(|_| "The move was interrupted.".to_owned())?;
    if let Err(error) = copied {
        tracing::warn!(%error, "folder move failed");
        return Err(match error {
            MoveError::Cancelled => "The move was cancelled. Nothing changed.".to_owned(),
            MoveError::Mismatch(_) => {
                "A copied file did not match its original. Nothing changed.".to_owned()
            }
            _ => "The files could not be copied. Nothing changed.".to_owned(),
        });
    }
    status.stage = "switching".to_owned();
    status.done_bytes = status.total_bytes;
    state.storage_control.set(status.clone());
    let _ = app.emit(PROGRESS_EVENT, &*status);

    let (kind, from, to) = (pending.kind, pending.from.clone(), pending.to.clone());
    let folder = path_key(&to);
    let switched = state
        .writer
        .call(move |db| {
            let moved = match kind {
                StorageKind::Cache => Vec::new(),
                StorageKind::Models => moved_profiles(&db.model_profiles()?, &from, &to),
            };
            db.complete_storage_move(kind, &folder, &moved)
        })
        .await;
    if !matches!(switched, Ok(Ok(()))) {
        tracing::warn!("could not record the moved folder");
        let (to, files) = (pending.to.clone(), relative_paths(&pending.files));
        let _ = tauri::async_runtime::spawn_blocking(move || remove_files(&to, &files)).await;
        return Err("The new folder could not be saved. Nothing changed.".to_owned());
    }
    if remove_old {
        let (from, files) = (pending.from.clone(), relative_paths(&pending.files));
        let _ = tauri::async_runtime::spawn_blocking(move || remove_files(&from, &files)).await;
    }
    Ok(())
}

fn relative_paths(files: &[(PathBuf, u64)]) -> Vec<PathBuf> {
    files.iter().map(|(path, _)| path.clone()).collect()
}

/// Profiles whose model or projector lived in the moved folder, repointed.
fn moved_profiles(
    profiles: &[mochi_db::ModelProfileRecord],
    from: &Path,
    to: &Path,
) -> Vec<MovedModelProfile> {
    // Recorded paths and the folder may differ only in canonical spelling,
    // such as a Windows verbatim prefix; the files still exist to resolve it.
    moved_profiles_from(profiles, &[canonical(from), from.to_path_buf()], to)
}

/// Profiles whose files lived under any of `folders`, spellings of one
/// folder now at `to`, repointed.
pub(crate) fn moved_profiles_from(
    profiles: &[mochi_db::ModelProfileRecord],
    folders: &[PathBuf],
    to: &Path,
) -> Vec<MovedModelProfile> {
    let repoint = |bytes: &[u8]| -> Option<Vec<u8>> {
        let path = path_from_key(&mochi_core::PathKey::from_bytes(bytes.to_vec())).ok()?;
        let relative = [canonical(&path), path]
            .into_iter()
            .find_map(|path| {
                folders
                    .iter()
                    .find_map(|folder| path.strip_prefix(folder).ok().map(Path::to_path_buf))
            })
            .filter(|relative| {
                relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            })?;
        Some(path_key(&to.join(relative)).as_bytes().to_vec())
    };
    profiles
        .iter()
        .filter_map(|profile| {
            let model = repoint(&profile.model_path_key);
            let projector = repoint(&profile.projector_path_key);
            (model.is_some() || projector.is_some()).then(|| MovedModelProfile {
                id: profile.id.clone(),
                model_path_key: model.unwrap_or_else(|| profile.model_path_key.clone()),
                projector_path_key: projector.unwrap_or_else(|| profile.projector_path_key.clone()),
            })
        })
        .collect()
}

/// Save a copy of the library database where the user chooses. The copy
/// holds folder paths, file names, analyses, edits, groups, and settings.
#[tauri::command]
pub async fn export_database(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Option<ExportedDatabaseDto>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Export the Mochi library")
        .set_file_name("mochi-library.sqlite")
        .add_filter("SQLite database", &["sqlite", "db"])
        .save_file(move |file| {
            let _ = sender.send(file);
        });
    let Some(file) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let destination = file
        .into_path()
        .map_err(|_| "the chosen file is not a local path".to_owned())?;
    let folder = destination
        .parent()
        .ok_or_else(|| "Choose a file in a folder.".to_owned())?;
    let folder = tokio::fs::canonicalize(folder)
        .await
        .map_err(|_| "The folder cannot be opened.".to_owned())?;
    if is_within(
        &folder,
        &canonical(&state.storage.data_dir),
        CaseSensitivity::assumed_for_host(),
    ) {
        return Err("Choose a folder outside Mochi's data folder.".to_owned());
    }
    let name = destination
        .file_name()
        .ok_or_else(|| "Choose a file name.".to_owned())?;
    let destination = folder.join(name);
    // Written beside the destination, then renamed over it, so a failed
    // export never leaves a partial file under the chosen name.
    let temporary = folder.join(format!(".mochi-export-{}.tmp", Uuid::new_v4()));
    let snapshot = temporary.clone();
    let exported = state
        .writer
        .call(move |db| db.export_snapshot(&snapshot))
        .await;
    if !matches!(exported, Ok(Ok(()))) {
        let _ = tokio::fs::remove_file(&temporary).await;
        tracing::warn!("database export failed");
        return Err("The library could not be exported.".to_owned());
    }
    if tokio::fs::rename(&temporary, &destination).await.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err("The export could not be saved under that name.".to_owned());
    }
    let size_bytes = tokio::fs::metadata(&destination)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    Ok(Some(ExportedDatabaseDto {
        path: display_path(&destination),
        size_bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: CaseSensitivity = CaseSensitivity::Sensitive;

    fn write(root: &Path, relative: &str, contents: &[u8]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn copies_verifies_and_removes_only_what_it_copied() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        write(from.path(), "previews/ab/one.jpg", b"one");
        write(from.path(), "runtimes/cpu/llama-server", b"binary");
        let files = list_files(from.path()).unwrap();
        assert_eq!(files.len(), 2);

        let mut done = Vec::new();
        let mut written = Vec::new();
        copy_verified(
            from.path(),
            &to.path().join("cache"),
            &files,
            &AtomicBool::new(false),
            &mut |bytes| done.push(bytes),
            &mut written,
        )
        .unwrap();
        assert_eq!(done, vec![3, 9]);
        assert_eq!(
            fs::read(to.path().join("cache/runtimes/cpu/llama-server")).unwrap(),
            b"binary"
        );

        write(from.path(), "previews/ab/new.jpg", b"arrived later");
        remove_files(from.path(), &relative_paths(&files));
        assert!(!from.path().join("runtimes").exists());
        assert!(from.path().join("previews/ab/new.jpg").exists());
    }

    #[test]
    fn cancelled_copy_reports_what_it_wrote() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        write(from.path(), "a", b"a");
        let files = list_files(from.path()).unwrap();
        let mut written = Vec::new();
        let result = copy_verified(
            from.path(),
            to.path(),
            &files,
            &AtomicBool::new(true),
            &mut |_| {},
            &mut written,
        );
        assert!(matches!(result, Err(MoveError::Cancelled)));
        assert!(written.is_empty());
    }

    #[test]
    fn compares_contents_not_only_sizes() {
        let directory = tempfile::tempdir().unwrap();
        write(directory.path(), "a", b"same size");
        write(directory.path(), "b", b"same SIZE");
        write(directory.path(), "c", b"same size");
        let path = |name: &str| directory.path().join(name);
        assert!(!same_contents(&path("a"), &path("b")).unwrap());
        assert!(same_contents(&path("a"), &path("c")).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let directory = tempfile::tempdir().unwrap();
        write(directory.path(), "real", b"x");
        std::os::unix::fs::symlink(directory.path().join("real"), directory.path().join("link"))
            .unwrap();
        assert!(matches!(
            list_files(directory.path()),
            Err(MoveError::Link(_))
        ));
    }

    #[test]
    fn targets_must_be_empty_and_apart_from_mochi_and_photo_folders() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let data = root.join("data");
        let cache = root.join("cache");
        let models = data.join("models");
        let photos = root.join("photos");
        for folder in [&data, &cache, &models, &photos] {
            fs::create_dir_all(folder).unwrap();
        }
        let check = |target: &Path| {
            check_target(
                target,
                &cache,
                &models,
                &data,
                std::slice::from_ref(&photos),
                CASE,
            )
        };
        assert_eq!(check(&cache), Err(TargetError::Current));
        assert_eq!(
            check(&cache.join("inner")),
            Err(TargetError::OverlapsCurrent)
        );
        assert_eq!(check(&data), Err(TargetError::DataFolder));
        assert_eq!(check(root), Err(TargetError::OverlapsCurrent));
        assert_eq!(check(&models.join("x")), Err(TargetError::OverlapsOther));
        assert_eq!(check(&photos.join("cache")), Err(TargetError::InsideSource));
        write(root, "busy/file", b"x");
        assert_eq!(check(&root.join("busy")), Err(TargetError::NotEmpty));
        // Test folders live in the temporary folder, so they carry its warning.
        assert_eq!(
            check(&root.join("new")).map(|warnings| warnings.len()),
            Ok(1)
        );
        assert!(check(&data.join("cache")).is_ok());
    }

    #[test]
    fn a_missing_chosen_folder_falls_back_to_the_default() {
        let root = tempfile::tempdir().unwrap();
        let default = root.path().join("default");
        let resolved = Folder::resolve(Some(root.path().join("gone")), default.clone());
        assert_eq!(
            (resolved.path, resolved.unavailable),
            (default.clone(), true)
        );
        let resolved = Folder::resolve(Some(root.path().to_path_buf()), default.clone());
        assert_eq!(
            (resolved.path.as_path(), resolved.unavailable),
            (root.path(), false)
        );
    }

    #[test]
    fn repoints_profiles_recorded_with_another_spelling_of_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        write(&models, "m.gguf", b"m");
        write(&models, "p.gguf", b"p");
        let dotted = models.join("..").join("models");
        let record = mochi_db::ModelProfileRecord {
            id: "bonsai".into(),
            kind: "bonsai".into(),
            model_identity: "m".into(),
            model_path_key: path_key(&dotted.join("m.gguf")).as_bytes().to_vec(),
            projector_path_key: path_key(&dotted.join("p.gguf")).as_bytes().to_vec(),
            verified_at: String::new(),
        };
        let moved = moved_profiles(&[record], &models, Path::new("/new"));
        assert_eq!(
            moved[0].projector_path_key,
            path_key(Path::new("/new/p.gguf")).as_bytes().to_vec()
        );
    }

    #[test]
    fn repoints_only_profiles_inside_the_moved_folder() {
        let profile = |id: &str, model: &str, projector: &str| mochi_db::ModelProfileRecord {
            id: id.into(),
            kind: "bonsai".into(),
            model_identity: "m".into(),
            model_path_key: path_key(Path::new(model)).as_bytes().to_vec(),
            projector_path_key: path_key(Path::new(projector)).as_bytes().to_vec(),
            verified_at: String::new(),
        };
        let moved = moved_profiles(
            &[
                profile("inside", "/old/models/m.gguf", "/old/models/p.gguf"),
                profile("elsewhere", "/mine/m.gguf", "/mine/p.gguf"),
            ],
            Path::new("/old/models"),
            Path::new("/new"),
        );
        assert_eq!(moved.len(), 1);
        assert_eq!(
            moved[0].model_path_key,
            path_key(Path::new("/new/m.gguf")).as_bytes().to_vec()
        );
    }
}
