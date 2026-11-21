//! Opening a group in Lightroom Classic by reference (ADR 0030).
//!
//! Mochi never reads or writes a Lightroom catalog. When the user asks, it
//! installs its plug-in into Lightroom's `Modules` folder. Opening a group
//! writes a handoff file (`mochi_core::handoff`) to Mochi's handoff folder
//! and starts Lightroom Classic; the plug-in adds the listed originals in
//! place and gathers them in a collection named after the group. Originals
//! are never copied, moved, or changed.
//!
//! While the plug-in is installed, Mochi also keeps a list of its groups in
//! the handoff folder, rewritten whenever groups or folders change, so a
//! group can be chosen from inside Lightroom Classic.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mochi_core::PathCodec;
use mochi_core::handoff::{
    CHOSEN_IMAGES_COLLECTION, GROUP_INDEX_FILE, GroupIndex, HandoffPhoto, IndexedGroup,
    LightroomHandoff,
};
use mochi_db::{GroupHandoff, GroupIndexEntry, HandoffLocation, LightroomWine, ReadPool};
use mochi_platform::{
    LightroomClassicHost, LightroomShortcut, NativeLightroomClassic, NativePathCodec,
    WineLightroomClassic, is_wine_prefix, lightroom_shortcuts, path_from_key, path_key,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::commands::asset_ids;
use crate::ipc::{
    LightroomPluginDto, LightroomPluginStatusDto, LightroomWineDto, LightroomWineFoundDto,
    OpenedInLightroomDto,
};
use crate::shell::{AppState, CommandResult, parse_id, read};

/// The plug-in folder's name inside Lightroom's `Modules` folder.
const PLUGIN_FOLDER: &str = "Mochi.lrplugin";
/// Written into the installed plug-in: where to look for handoff files.
const HANDOFF_FOLDER_FILE: &str = "handoff-folder.txt";
/// Mochi's folder of pending handoff files, inside its data folder.
const HANDOFF_FOLDER: &str = "lightroom-handoff";

/// The plug-in's files, embedded so the installed copy always matches this
/// build of Mochi.
const PLUGIN_FILES: &[(&str, &str)] = &[
    (
        "Info.lua",
        include_str!("../lightroom/Mochi.lrplugin/Info.lua"),
    ),
    (
        "Init.lua",
        include_str!("../lightroom/Mochi.lrplugin/Init.lua"),
    ),
    (
        "Shutdown.lua",
        include_str!("../lightroom/Mochi.lrplugin/Shutdown.lua"),
    ),
    (
        "OpenPending.lua",
        include_str!("../lightroom/Mochi.lrplugin/OpenPending.lua"),
    ),
    (
        "OpenGroup.lua",
        include_str!("../lightroom/Mochi.lrplugin/OpenGroup.lua"),
    ),
    (
        "MochiPicker.lua",
        include_str!("../lightroom/Mochi.lrplugin/MochiPicker.lua"),
    ),
    (
        "MochiState.lua",
        include_str!("../lightroom/Mochi.lrplugin/MochiState.lua"),
    ),
    (
        "MochiHandoff.lua",
        include_str!("../lightroom/Mochi.lrplugin/MochiHandoff.lua"),
    ),
    (
        "MochiImport.lua",
        include_str!("../lightroom/Mochi.lrplugin/MochiImport.lua"),
    ),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginStatus {
    /// Lightroom Classic does not run on this system.
    Unsupported,
    /// Lightroom Classic has not run for this user.
    NotDetected,
    NotInstalled,
    /// Installed by another version of Mochi, or pointing at another
    /// handoff folder.
    Outdated,
    Installed,
}

/// The folder Mochi writes handoff files to.
pub fn handoff_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(HANDOFF_FOLDER)
}

/// The handoff folder as Lightroom names it.
fn handoff_folder_text(host: &dyn LightroomClassicHost, handoff: &Path) -> io::Result<String> {
    host.lightroom_path(handoff)
        .map(|path| format!("{path}\n"))
        .ok_or_else(|| io::Error::other("Lightroom Classic cannot reach Mochi's data folder"))
}

fn expected_files(
    host: &dyn LightroomClassicHost,
    handoff: &Path,
) -> io::Result<Vec<(&'static str, String)>> {
    let mut files: Vec<(&str, String)> = PLUGIN_FILES
        .iter()
        .map(|(name, contents)| (*name, (*contents).to_owned()))
        .collect();
    files.push((HANDOFF_FOLDER_FILE, handoff_folder_text(host, handoff)?));
    Ok(files)
}

pub fn plugin_status(host: &dyn LightroomClassicHost, handoff: &Path) -> PluginStatus {
    let Some(modules) = host.modules_dir() else {
        return PluginStatus::Unsupported;
    };
    if !modules.parent().is_some_and(Path::is_dir) {
        return PluginStatus::NotDetected;
    }
    let plugin = modules.join(PLUGIN_FOLDER);
    if !plugin.join("Info.lua").is_file() {
        return PluginStatus::NotInstalled;
    }
    let Ok(expected) = expected_files(host, handoff) else {
        return PluginStatus::Outdated;
    };
    let current = expected.iter().all(|(name, contents)| {
        fs::read(plugin.join(name)).is_ok_and(|bytes| bytes == contents.as_bytes())
    });
    if current {
        PluginStatus::Installed
    } else {
        PluginStatus::Outdated
    }
}

/// Install or update the plug-in. The new copy is written beside the old
/// one and swapped in by renaming, so a failure leaves the previous plug-in
/// working.
pub fn install_plugin(host: &dyn LightroomClassicHost, handoff: &Path) -> io::Result<()> {
    let modules = host.modules_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "Lightroom Classic does not run on this system",
        )
    })?;
    if !modules.parent().is_some_and(Path::is_dir) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Lightroom Classic has not been opened on this computer",
        ));
    }
    fs::create_dir_all(handoff)?;
    fs::create_dir_all(&modules)?;
    let files = expected_files(host, handoff)?;
    let id = Uuid::new_v4();
    let staged = modules.join(format!(".{PLUGIN_FOLDER}.{id}.new"));
    let write = || -> io::Result<()> {
        fs::create_dir(&staged)?;
        for (name, contents) in &files {
            fs::write(staged.join(name), contents)?;
        }
        Ok(())
    };
    if let Err(error) = write() {
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    let plugin = modules.join(PLUGIN_FOLDER);
    let previous = modules.join(format!(".{PLUGIN_FOLDER}.{id}.old"));
    let had_previous = plugin.exists();
    if had_previous && let Err(error) = fs::rename(&plugin, &previous) {
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    if let Err(error) = fs::rename(&staged, &plugin) {
        if had_previous {
            let _ = fs::rename(&previous, &plugin);
        }
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    if had_previous {
        let _ = fs::remove_dir_all(&previous);
    }
    Ok(())
}

/// Remove the plug-in Mochi installed, and the group list kept for it.
/// Collections and photographs it added stay in the catalog.
pub fn remove_plugin(host: &dyn LightroomClassicHost, handoff: &Path) -> io::Result<()> {
    let Some(modules) = host.modules_dir() else {
        return Ok(());
    };
    {
        let _writing = GROUP_INDEX_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match fs::remove_file(handoff.join(GROUP_INDEX_FILE)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    let plugin = modules.join(PLUGIN_FOLDER);
    // Only a folder holding Mochi's own plug-in is ever deleted.
    let ours = fs::read_to_string(plugin.join("Info.lua"))
        .is_ok_and(|info| info.contains("\"co.paradas.mochi.lightroom\""));
    if !ours {
        return Ok(());
    }
    fs::remove_dir_all(plugin)
}

/// What one handoff sent, and what it had to leave out.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HandoffOutcome {
    pub sent: u64,
    pub offline: u64,
    pub missing: u64,
    /// Images whose every copy has a path Lightroom cannot be given.
    pub unrepresentable: u64,
}

/// Native paths of a group's available copies, in the database's order.
pub fn build_handoff(
    host: &dyn LightroomClassicHost,
    group_id: Uuid,
    group: GroupHandoff,
) -> (LightroomHandoff, HandoffOutcome) {
    let mut outcome = HandoffOutcome {
        offline: group.offline,
        missing: group.missing,
        ..HandoffOutcome::default()
    };
    let mut photos = Vec::with_capacity(group.available.len());
    for asset in group.available {
        let paths = lightroom_paths(host, &asset.locations);
        if paths.is_empty() {
            outcome.unrepresentable += 1;
        } else {
            photos.push(HandoffPhoto {
                asset_id: asset.asset_id,
                paths,
            });
        }
    }
    outcome.sent = photos.len() as u64;
    (
        LightroomHandoff {
            request_id: Uuid::new_v4(),
            group_id,
            group_name: group.name,
            photos,
        },
        outcome,
    )
}

/// The paths Lightroom is given for an image's copies, each under every name
/// Lightroom may know it by so a photo already in the catalog is found,
/// skipping copies that cannot be decoded here or that Lightroom cannot name.
fn lightroom_paths(host: &dyn LightroomClassicHost, locations: &[HandoffLocation]) -> Vec<String> {
    locations
        .iter()
        .filter_map(|location| {
            let root = path_from_key(&location.source_root).ok()?;
            let relative = NativePathCodec.decode(&location.relative_path).ok()?;
            Some(host.lightroom_paths(&root.join(relative)))
        })
        .flatten()
        .fold(Vec::new(), |mut paths, path| {
            // Two copies can share a name under different drive letters.
            if !paths.contains(&path) {
                paths.push(path);
            }
            paths
        })
}

/// The group list for the plug-in. Images with no usable path, and groups
/// left with no images, are not offered.
pub fn build_group_index(
    host: &dyn LightroomClassicHost,
    groups: Vec<GroupIndexEntry>,
) -> GroupIndex {
    let groups = groups
        .into_iter()
        .filter_map(|group| {
            let photos: Vec<HandoffPhoto> = group
                .assets
                .iter()
                .filter_map(|asset| {
                    let paths = lightroom_paths(host, &asset.locations);
                    (!paths.is_empty()).then_some(HandoffPhoto {
                        asset_id: asset.asset_id,
                        paths,
                    })
                })
                .collect();
            (!photos.is_empty()).then_some(IndexedGroup {
                group_id: group.id,
                group_name: group.name,
                photos,
            })
        })
        .collect();
    GroupIndex { groups }
}

/// Serializes group list writes, so an older list never replaces a newer
/// one and removal never races a write.
static GROUP_INDEX_LOCK: Mutex<()> = Mutex::new(());

/// Rewrite the group list while the plug-in is installed. Without the
/// plug-in nothing is written.
pub fn refresh_group_index(
    host: &dyn LightroomClassicHost,
    handoff: &Path,
    reads: &ReadPool,
) -> io::Result<()> {
    let _writing = GROUP_INDEX_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !matches!(
        plugin_status(host, handoff),
        PluginStatus::Installed | PluginStatus::Outdated
    ) {
        return Ok(());
    }
    let groups = reads
        .get()
        .and_then(|reader| reader.group_index())
        .map_err(io::Error::other)?;
    write_atomically(
        handoff,
        GROUP_INDEX_FILE,
        &build_group_index(host, groups).encode(),
    )
}

/// Refresh the group list in the background after groups or folders change.
pub(crate) fn spawn_group_index_refresh(state: &AppState) {
    let reads = state.reads.clone();
    let handoff = handoff_dir(&state.storage.data_dir);
    tauri::async_runtime::spawn_blocking(move || {
        let wine = reads.get().and_then(|reader| reader.lightroom_wine());
        let Ok(wine) = wine else {
            return;
        };
        if let Err(error) = refresh_group_index(&*host_for(wine.as_ref()), &handoff, &reads) {
            tracing::warn!(kind = ?error.kind(), "Lightroom group list could not be written");
        }
    });
}

/// Whether this system can use Lightroom Classic under Wine.
const WINE_SUPPORTED: bool = cfg!(target_os = "linux");

/// The Lightroom Classic Mochi works with: the native one on Windows and
/// macOS, or on Linux the one under Wine the user set up.
fn host_for(wine: Option<&LightroomWine>) -> Arc<dyn LightroomClassicHost> {
    if WINE_SUPPORTED
        && let Some(wine) = wine
        && let Ok(prefix) = path_from_key(&wine.prefix)
    {
        let shortcut = wine
            .shortcut
            .as_ref()
            .and_then(|shortcut| path_from_key(shortcut).ok());
        return Arc::new(WineLightroomClassic::new(prefix, shortcut));
    }
    Arc::new(NativeLightroomClassic)
}

async fn current_host(
    state: &State<'_, AppState>,
) -> CommandResult<(Arc<dyn LightroomClassicHost>, Option<LightroomWine>)> {
    let wine = read(state, |reader| reader.lightroom_wine()).await?;
    Ok((host_for(wine.as_ref()), wine))
}

/// Write `name` in `folder` so the plug-in only ever sees a complete file.
fn write_atomically(folder: &Path, name: &str, contents: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!(".{}.tmp", Uuid::new_v4()));
    if let Err(error) = fs::write(&temporary, contents) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, folder.join(name)).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

/// Write a handoff so the plug-in only ever sees a complete file. A newer
/// request for the same group replaces a pending one.
pub fn write_handoff(handoff_dir: &Path, handoff: &LightroomHandoff) -> io::Result<()> {
    write_atomically(handoff_dir, &handoff.file_name(), &handoff.encode())
}

fn status_dto(status: PluginStatus) -> LightroomPluginStatusDto {
    match status {
        PluginStatus::Unsupported => LightroomPluginStatusDto::Unsupported,
        PluginStatus::NotDetected => LightroomPluginStatusDto::NotDetected,
        PluginStatus::NotInstalled => LightroomPluginStatusDto::NotInstalled,
        PluginStatus::Outdated => LightroomPluginStatusDto::Outdated,
        PluginStatus::Installed => LightroomPluginStatusDto::Installed,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| "the request was interrupted".to_owned())
}

/// The Lightroom Classic shortcut the user's menus offer with a usable
/// Wine prefix, if any.
fn found_wine_shortcut() -> Option<(LightroomShortcut, PathBuf)> {
    lightroom_shortcuts().into_iter().find_map(|shortcut| {
        let prefix = shortcut.prefix.clone()?;
        Some((shortcut, prefix))
    })
}

fn plugin_dto(
    host: &dyn LightroomClassicHost,
    handoff: &Path,
    wine: Option<&LightroomWine>,
) -> LightroomPluginDto {
    let status = status_dto(plugin_status(host, handoff));
    let wine = WINE_SUPPORTED.then(|| match wine {
        Some(wine) => {
            // The shortcut's name and launcher, as the menus show it now.
            let shortcut = wine
                .shortcut
                .as_ref()
                .and_then(|shortcut| path_from_key(shortcut).ok())
                .map(|path| {
                    lightroom_shortcuts()
                        .into_iter()
                        .find(|shortcut| shortcut.path == path)
                        .map_or_else(
                            || {
                                let name = path.file_stem().unwrap_or_default();
                                (name.to_string_lossy().into_owned(), "Wine".to_owned())
                            },
                            |shortcut| (shortcut.name, shortcut.launcher),
                        )
                });
            let launcher = shortcut
                .as_ref()
                .map_or_else(|| "Wine".to_owned(), |(_, launcher)| launcher.clone());
            LightroomWineDto {
                prefix: path_from_key(&wine.prefix)
                    .ok()
                    .map(|prefix| prefix.display().to_string()),
                shortcut: shortcut.map(|(name, _)| name),
                launcher: Some(launcher),
                found: None,
            }
        }
        None => LightroomWineDto {
            prefix: None,
            shortcut: None,
            launcher: None,
            found: found_wine_shortcut().map(|(shortcut, prefix)| LightroomWineFoundDto {
                shortcut: shortcut.name,
                prefix: prefix.display().to_string(),
                launcher: shortcut.launcher,
            }),
        },
    });
    LightroomPluginDto { status, wine }
}

#[tauri::command]
pub async fn get_lightroom_plugin(state: State<'_, AppState>) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let (host, wine) = current_host(&state).await?;
    blocking(move || plugin_dto(&*host, &handoff, wine.as_ref())).await
}

#[tauri::command]
pub async fn install_lightroom_plugin(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let reads = state.reads.clone();
    let (host, wine) = current_host(&state).await?;
    blocking(move || -> io::Result<LightroomPluginDto> {
        install_plugin(&*host, &handoff)?;
        if let Err(error) = refresh_group_index(&*host, &handoff, &reads) {
            tracing::warn!(kind = ?error.kind(), "Lightroom group list could not be written");
        }
        Ok(plugin_dto(&*host, &handoff, wine.as_ref()))
    })
    .await?
    .map_err(|error| match error.kind() {
        io::ErrorKind::Unsupported => "Lightroom Classic does not run on this system.".to_owned(),
        io::ErrorKind::NotFound => {
            "Open Lightroom Classic once on this computer, then install the plug-in.".to_owned()
        }
        _ => {
            tracing::warn!(kind = ?error.kind(), "Lightroom plug-in install failed");
            "The plug-in could not be installed. Quit Lightroom Classic and try again.".to_owned()
        }
    })
}

#[tauri::command]
pub async fn remove_lightroom_plugin(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let (host, wine) = current_host(&state).await?;
    blocking(move || {
        remove_plugin(&*host, &handoff).map(|()| plugin_dto(&*host, &handoff, wine.as_ref()))
    })
    .await?
    .map_err(|error| {
        tracing::warn!(kind = ?error.kind(), "Lightroom plug-in removal failed");
        "The plug-in could not be removed. Quit Lightroom Classic and try again.".to_owned()
    })
}

/// Remember where Lightroom Classic runs under Wine. A different prefix
/// means a different Lightroom: Mochi's plug-in leaves the previous one.
async fn set_wine(
    state: &State<'_, AppState>,
    prefix: PathBuf,
    shortcut: Option<PathBuf>,
) -> CommandResult<LightroomPluginDto> {
    if !WINE_SUPPORTED {
        return Err("Lightroom Classic under Wine is only for Linux.".to_owned());
    }
    let handoff = handoff_dir(&state.storage.data_dir);
    let (previous, _) = current_host(state).await?;
    let wine = LightroomWine {
        prefix: path_key(&prefix),
        shortcut: shortcut.as_deref().map(path_key),
    };
    let stored = wine.clone();
    state
        .writer
        .call(move |db| db.set_lightroom_wine(Some(&stored)))
        .await
        .map_err(|_| "The setting could not be saved.".to_owned())?
        .map_err(|_| "The setting could not be saved.".to_owned())?;
    let host = host_for(Some(&wine));
    blocking(move || {
        if previous.modules_dir() != host.modules_dir() {
            let _ = remove_plugin(&*previous, &handoff);
        }
        plugin_dto(&*host, &handoff, Some(&wine))
    })
    .await
}

/// Use the Lightroom Classic shortcut found in the application menus and
/// the Wine prefix its command names.
#[tauri::command]
pub async fn use_found_lightroom_wine(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let (shortcut, prefix) = blocking(found_wine_shortcut)
        .await?
        .ok_or_else(|| "No Lightroom Classic shortcut with a Wine folder was found.".to_owned())?;
    set_wine(&state, prefix, Some(shortcut.path)).await
}

/// Ask for the Wine prefix Lightroom Classic runs in.
#[tauri::command]
pub async fn choose_lightroom_wine_prefix(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Option<LightroomPluginDto>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Choose the Wine folder Lightroom Classic runs in")
        .pick_folder(move |folder| {
            let _ = sender.send(folder);
        });
    let Some(folder) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let prefix = folder
        .into_path()
        .map_err(|_| "the chosen folder is not a local path".to_owned())?;
    let (prefix, shortcut) = blocking(move || -> Result<(PathBuf, Option<PathBuf>), String> {
        let prefix = fs::canonicalize(&prefix)
            .map_err(|_| "The chosen folder could not be opened.".to_owned())?;
        if !is_wine_prefix(&prefix) {
            return Err(
                "This is not a Wine folder: it has no drive_c and dosdevices folders.".to_owned(),
            );
        }
        // Prefer the shortcut that names this prefix, then any Lightroom one.
        let shortcuts = lightroom_shortcuts();
        let shortcut = shortcuts
            .iter()
            .find(|shortcut| {
                shortcut
                    .prefix
                    .as_ref()
                    .and_then(|named| fs::canonicalize(named).ok())
                    .is_some_and(|named| named == prefix)
            })
            .or_else(|| shortcuts.first())
            .map(|shortcut| shortcut.path.clone());
        Ok((prefix, shortcut))
    })
    .await??;
    set_wine(&state, prefix, shortcut).await.map(Some)
}

/// Stop using Lightroom Classic under Wine, removing Mochi's plug-in from it.
#[tauri::command]
pub async fn forget_lightroom_wine(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let (host, _) = current_host(&state).await?;
    blocking({
        let handoff = handoff.clone();
        move || remove_plugin(&*host, &handoff)
    })
    .await?
    .map_err(|_| {
        "The plug-in could not be removed. Quit Lightroom Classic and try again.".to_owned()
    })?;
    state
        .writer
        .call(|db| db.set_lightroom_wine(None))
        .await
        .map_err(|_| "The setting could not be saved.".to_owned())?
        .map_err(|_| "The setting could not be saved.".to_owned())?;
    blocking(move || plugin_dto(&NativeLightroomClassic, &handoff, None)).await
}

/// Send a group to Lightroom Classic and start it. Lightroom adds the
/// originals in place; nothing is copied.
#[tauri::command]
pub async fn open_group_in_lightroom(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<OpenedInLightroomDto> {
    let group_id = parse_id(&id)?;
    let host = ready_host(&state).await?;
    let group = read(&state, move |reader| reader.group_handoff(group_id))
        .await
        .map_err(|_| "This group no longer exists.".to_owned())?;
    send(&state, host, group_id, group, "this group's").await
}

/// Send images chosen in the library to Lightroom Classic, into the
/// `Opened from Mochi` collection, and start it.
#[tauri::command]
pub async fn open_assets_in_lightroom(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CommandResult<OpenedInLightroomDto> {
    let ids = asset_ids(&ids)?;
    let host = ready_host(&state).await?;
    let images = read(&state, move |reader| {
        reader.assets_handoff(&ids, CHOSEN_IMAGES_COLLECTION)
    })
    .await?;
    // A request id of its own keeps each request in its own file, so one
    // sent while another is pending does not replace it.
    send(&state, host, Uuid::new_v4(), images, "these").await
}

/// The Lightroom Classic in use, once its plug-in is installed and current.
async fn ready_host(state: &State<'_, AppState>) -> CommandResult<Arc<dyn LightroomClassicHost>> {
    let handoff_folder = handoff_dir(&state.storage.data_dir);
    let (host, _) = current_host(state).await?;
    let installed = {
        let host = host.clone();
        blocking(move || plugin_status(&*host, &handoff_folder)).await?
    };
    match installed {
        PluginStatus::Installed => Ok(host),
        PluginStatus::Outdated => Err(
            "Update the Lightroom Classic plug-in in Settings, then restart Lightroom Classic."
                .to_owned(),
        ),
        PluginStatus::Unsupported => {
            Err("Lightroom Classic does not run on this system.".to_owned())
        }
        PluginStatus::NotDetected | PluginStatus::NotInstalled => {
            Err("Install the Lightroom Classic plug-in in Settings first.".to_owned())
        }
    }
}

async fn send(
    state: &State<'_, AppState>,
    host: Arc<dyn LightroomClassicHost>,
    group_id: Uuid,
    group: GroupHandoff,
    whose: &str,
) -> CommandResult<OpenedInLightroomDto> {
    let handoff_folder = handoff_dir(&state.storage.data_dir);
    let (handoff, outcome) = build_handoff(&*host, group_id, group);
    if handoff.photos.is_empty() {
        return Err(format!(
            "None of {whose} images are available. Connect their folders and try again."
        ));
    }
    let launched = blocking(move || -> io::Result<bool> {
        write_handoff(&handoff_folder, &handoff)?;
        Ok(match host.launch() {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "Lightroom Classic did not start");
                false
            }
        })
    })
    .await?
    .map_err(|error| {
        tracing::warn!(kind = ?error.kind(), "Lightroom handoff could not be written");
        "The images could not be sent to Lightroom Classic.".to_owned()
    })?;
    Ok(OpenedInLightroomDto {
        sent: outcome.sent,
        offline: outcome.offline,
        missing: outcome.missing,
        unrepresentable: outcome.unrepresentable,
        lightroom_started: launched,
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use mochi_core::PathKey;
    use mochi_db::{HandoffAsset, HandoffLocation};
    use mochi_platform::{display_path, path_key};

    use super::*;

    struct FakeLightroom(Option<PathBuf>);

    impl LightroomClassicHost for FakeLightroom {
        fn modules_dir(&self) -> Option<PathBuf> {
            self.0.clone()
        }
        fn launch(&self) -> io::Result<()> {
            Ok(())
        }
    }

    fn lightroom(root: &Path) -> FakeLightroom {
        FakeLightroom(Some(root.join("Adobe").join("Lightroom").join("Modules")))
    }

    #[test]
    fn install_requires_lightroom_and_reports_its_state() {
        let root = tempfile::tempdir().unwrap();
        let handoff = root.path().join("Mochi").join(HANDOFF_FOLDER);
        let host = lightroom(root.path());
        assert_eq!(
            plugin_status(&FakeLightroom(None), &handoff),
            PluginStatus::Unsupported
        );
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::NotDetected);
        assert_eq!(
            install_plugin(&host, &handoff).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );

        fs::create_dir_all(root.path().join("Adobe").join("Lightroom")).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::NotInstalled);
        install_plugin(&host, &handoff).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::Installed);
        assert!(handoff.is_dir());
        let plugin = host.0.as_ref().unwrap().join(PLUGIN_FOLDER);
        assert_eq!(
            fs::read_to_string(plugin.join(HANDOFF_FOLDER_FILE)).unwrap(),
            format!("{}\n", handoff.display())
        );

        // Another data folder, or a changed file, needs an update.
        let moved = root.path().join("Elsewhere");
        assert_eq!(plugin_status(&host, &moved), PluginStatus::Outdated);
        fs::write(plugin.join("Init.lua"), "-- old").unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::Outdated);
        install_plugin(&host, &handoff).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::Installed);
        let leftovers: Vec<_> = fs::read_dir(host.0.as_ref().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from(PLUGIN_FOLDER)]);

        fs::write(handoff.join(GROUP_INDEX_FILE), "mochi-groups\t1\nend\n").unwrap();
        remove_plugin(&host, &handoff).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::NotInstalled);
        assert!(
            !handoff.join(GROUP_INDEX_FILE).exists(),
            "the group list goes too"
        );
        assert!(
            handoff.is_dir(),
            "pending requests are not Lightroom's to delete"
        );
    }

    #[test]
    fn removal_never_deletes_a_plugin_mochi_did_not_install() {
        let root = tempfile::tempdir().unwrap();
        let host = lightroom(root.path());
        let plugin = host.0.as_ref().unwrap().join(PLUGIN_FOLDER);
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("Info.lua"),
            "return { LrToolkitIdentifier = \"x\" }",
        )
        .unwrap();
        let handoff = root.path().join(HANDOFF_FOLDER);
        remove_plugin(&host, &handoff).unwrap();
        assert!(plugin.join("Info.lua").is_file());
        remove_plugin(&FakeLightroom(None), &handoff).unwrap();
    }

    fn location(root: &Path, relative: &str) -> HandoffLocation {
        HandoffLocation {
            source_root: path_key(root),
            relative_path: NativePathCodec.encode(Path::new(relative)),
        }
    }

    #[test]
    fn handoffs_list_native_paths_and_count_what_was_left_out() {
        let root = tempfile::tempdir().unwrap();
        let (first, second, unreadable) =
            (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let group = GroupHandoff {
            name: "Picks".to_owned(),
            available: vec![
                HandoffAsset {
                    asset_id: first,
                    locations: vec![
                        location(root.path(), "a/one.cr3"),
                        location(&root.path().join("backup"), "one.cr3"),
                    ],
                },
                HandoffAsset {
                    asset_id: second,
                    locations: vec![location(root.path(), "two.nef")],
                },
                HandoffAsset {
                    asset_id: unreadable,
                    // A key from another platform cannot be decoded here.
                    locations: vec![HandoffLocation {
                        source_root: PathKey::from_bytes(vec![0xff, 1]),
                        relative_path: PathKey::from_bytes(vec![0xff, 1]),
                    }],
                },
            ],
            offline: 2,
            missing: 1,
        };
        let group_id = Uuid::from_u128(9);
        let (handoff, outcome) = build_handoff(&NativeLightroomClassic, group_id, group);
        assert_eq!(
            outcome,
            HandoffOutcome {
                sent: 2,
                offline: 2,
                missing: 1,
                unrepresentable: 1
            }
        );
        let text = |path: PathBuf| path.to_str().unwrap().to_owned();
        assert_eq!(handoff.group_name, "Picks");
        assert_eq!(
            handoff.photos,
            vec![
                HandoffPhoto {
                    asset_id: first,
                    paths: vec![
                        text(root.path().join("a/one.cr3")),
                        text(root.path().join("backup").join("one.cr3")),
                    ],
                },
                HandoffPhoto {
                    asset_id: second,
                    paths: vec![text(root.path().join("two.nef"))],
                },
            ]
        );

        let folder = root.path().join(HANDOFF_FOLDER);
        write_handoff(&folder, &handoff).unwrap();
        let (newer, _) = build_handoff(
            &NativeLightroomClassic,
            group_id,
            GroupHandoff {
                name: "Picks".to_owned(),
                available: vec![],
                offline: 0,
                missing: 0,
            },
        );
        write_handoff(&folder, &newer).unwrap();
        let files: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(
            files,
            vec![folder.join(handoff.file_name())],
            "one request per group"
        );
        assert_eq!(fs::read_to_string(&files[0]).unwrap(), newer.encode());
    }

    #[test]
    fn group_lists_offer_groups_with_usable_paths() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let unusable = HandoffLocation {
            source_root: PathKey::from_bytes(vec![0xff, 1]),
            relative_path: PathKey::from_bytes(vec![0xff, 1]),
        };
        let index = build_group_index(
            &NativeLightroomClassic,
            vec![
                GroupIndexEntry {
                    id: Uuid::from_u128(10),
                    name: "Picks".to_owned(),
                    assets: vec![
                        HandoffAsset {
                            asset_id: first,
                            locations: vec![unusable.clone(), location(root.path(), "a/one.cr3")],
                        },
                        HandoffAsset {
                            asset_id: second,
                            locations: vec![unusable.clone()],
                        },
                    ],
                },
                GroupIndexEntry {
                    id: Uuid::from_u128(11),
                    name: "Unusable".to_owned(),
                    assets: vec![HandoffAsset {
                        asset_id: second,
                        locations: vec![unusable],
                    }],
                },
            ],
        );
        assert_eq!(
            index,
            GroupIndex {
                groups: vec![IndexedGroup {
                    group_id: Uuid::from_u128(10),
                    group_name: "Picks".to_owned(),
                    photos: vec![HandoffPhoto {
                        asset_id: first,
                        paths: vec![display_path(&root.path().join("a").join("one.cr3"))],
                    }],
                }],
            }
        );
    }

    /// Lightroom reaching only `reachable`, naming files there like Wine.
    struct WineLike {
        modules: PathBuf,
        reachable: PathBuf,
    }

    impl LightroomClassicHost for WineLike {
        fn modules_dir(&self) -> Option<PathBuf> {
            Some(self.modules.clone())
        }
        fn launch(&self) -> io::Result<()> {
            Ok(())
        }
        fn lightroom_paths(&self, path: &Path) -> Vec<String> {
            let Ok(rest) = path.strip_prefix(&self.reachable) else {
                return Vec::new();
            };
            let parts: Vec<String> = rest
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            let name = parts.join("\\");
            vec![format!("Y:\\{name}"), format!("Z:\\{name}")]
        }
    }

    #[test]
    fn lightroom_under_wine_gets_paths_as_wine_names_them() {
        let root = tempfile::tempdir().unwrap();
        let reachable = root.path().join("visible");
        let host = WineLike {
            modules: root.path().join("Lightroom").join("Modules"),
            reachable: reachable.clone(),
        };
        fs::create_dir_all(root.path().join("Lightroom")).unwrap();
        let handoff = reachable.join("Mochi").join(HANDOFF_FOLDER);
        install_plugin(&host, &handoff).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::Installed);
        assert_eq!(
            fs::read_to_string(host.modules.join(PLUGIN_FOLDER).join(HANDOFF_FOLDER_FILE)).unwrap(),
            format!("Y:\\Mochi\\{HANDOFF_FOLDER}\n")
        );
        let unreachable = root.path().join("hidden").join(HANDOFF_FOLDER);
        assert!(install_plugin(&host, &unreachable).is_err());

        let (seen, unseen) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let group = GroupHandoff {
            name: "Picks".to_owned(),
            available: vec![
                HandoffAsset {
                    asset_id: seen,
                    locations: vec![
                        location(&root.path().join("hidden"), "a.cr3"),
                        location(&reachable, "b/a.cr3"),
                    ],
                },
                HandoffAsset {
                    asset_id: unseen,
                    locations: vec![location(&root.path().join("hidden"), "c.cr3")],
                },
            ],
            offline: 0,
            missing: 0,
        };
        let (handoff, outcome) = build_handoff(&host, Uuid::from_u128(9), group);
        assert_eq!((outcome.sent, outcome.unrepresentable), (1, 1));
        assert_eq!(
            handoff.photos[0].paths,
            vec![r"Y:\b\a.cr3".to_owned(), r"Z:\b\a.cr3".to_owned()]
        );
    }

    #[test]
    fn group_lists_are_written_only_while_the_plug_in_is_installed() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("library.sqlite");
        drop(mochi_db::Database::open(&database).unwrap());
        let reads = ReadPool::open(&database, mochi_db::ReadPoolOptions::default()).unwrap();
        let handoff = root.path().join("Mochi").join(HANDOFF_FOLDER);
        let list = handoff.join(GROUP_INDEX_FILE);
        let host = lightroom(root.path());

        refresh_group_index(&FakeLightroom(None), &handoff, &reads).unwrap();
        fs::create_dir_all(root.path().join("Adobe").join("Lightroom")).unwrap();
        refresh_group_index(&host, &handoff, &reads).unwrap();
        assert!(!list.exists(), "nothing is written without the plug-in");

        install_plugin(&host, &handoff).unwrap();
        refresh_group_index(&host, &handoff, &reads).unwrap();
        assert_eq!(fs::read_to_string(&list).unwrap(), "mochi-groups\t1\nend\n");
        let names: Vec<_> = fs::read_dir(&handoff)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(GROUP_INDEX_FILE)]);

        remove_plugin(&host, &handoff).unwrap();
        assert!(!list.exists());
        refresh_group_index(&host, &handoff, &reads).unwrap();
        assert!(!list.exists(), "removal stops the list");
    }

    /// The plug-in's own tests, against a fake Lightroom SDK. They need a
    /// Lua 5.1 interpreter, which Lightroom Classic embeds.
    #[test]
    fn lightroom_plugin_lua_tests() {
        let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("lightroom");
        let Some(lua) = ["lua5.1", "lua"].into_iter().find(|lua| {
            Command::new(lua)
                .args(["-e", "assert(_VERSION == 'Lua 5.1')"])
                .output()
                .is_ok_and(|output| output.status.success())
        }) else {
            eprintln!("skipped: Lua 5.1 is not installed");
            return;
        };
        let output = Command::new(lua)
            .arg(plugin.join("tests").join("run.lua"))
            .arg(&plugin)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
