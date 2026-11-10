//! Opening a group in Lightroom Classic by reference (ADR 0030).
//!
//! Mochi never reads or writes a Lightroom catalog. When the user asks, it
//! installs its plug-in into Lightroom's `Modules` folder. Opening a group
//! writes a handoff file (`mochi_core::handoff`) to Mochi's handoff folder
//! and starts Lightroom Classic; the plug-in adds the listed originals in
//! place and gathers them in a collection named after the group. Originals
//! are never copied, moved, or changed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mochi_core::PathCodec;
use mochi_core::handoff::{HandoffPhoto, LightroomHandoff};
use mochi_db::GroupHandoff;
use mochi_platform::{
    LightroomClassicHost, NativeLightroomClassic, NativePathCodec, display_path, path_from_key,
};
use tauri::State;
use uuid::Uuid;

use crate::ipc::{LightroomPluginDto, LightroomPluginStatusDto, OpenedInLightroomDto};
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

fn handoff_folder_text(handoff: &Path) -> io::Result<String> {
    handoff
        .to_str()
        .map(|path| format!("{path}\n"))
        .ok_or_else(|| io::Error::other("Mochi's data folder path is not valid Unicode"))
}

fn expected_files(handoff: &Path) -> io::Result<Vec<(&'static str, String)>> {
    let mut files: Vec<(&str, String)> = PLUGIN_FILES
        .iter()
        .map(|(name, contents)| (*name, (*contents).to_owned()))
        .collect();
    files.push((HANDOFF_FOLDER_FILE, handoff_folder_text(handoff)?));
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
    let Ok(expected) = expected_files(handoff) else {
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
    let files = expected_files(handoff)?;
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

/// Remove the plug-in Mochi installed. Collections and photographs it added
/// stay in the catalog.
pub fn remove_plugin(host: &dyn LightroomClassicHost) -> io::Result<()> {
    let Some(modules) = host.modules_dir() else {
        return Ok(());
    };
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
pub fn build_handoff(group_id: Uuid, group: GroupHandoff) -> (LightroomHandoff, HandoffOutcome) {
    let mut outcome = HandoffOutcome {
        offline: group.offline,
        missing: group.missing,
        ..HandoffOutcome::default()
    };
    let mut photos = Vec::with_capacity(group.available.len());
    for asset in group.available {
        let paths: Vec<String> = asset
            .locations
            .iter()
            .filter_map(|location| {
                let root = path_from_key(&location.source_root).ok()?;
                let relative = NativePathCodec.decode(&location.relative_path).ok()?;
                let path = root.join(relative);
                // Lightroom is given the path people see, without the
                // Windows verbatim prefix `canonicalize` adds to roots.
                path.to_str().map(|_| display_path(&path))
            })
            .collect();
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

/// Write a handoff so the plug-in only ever sees a complete file. A newer
/// request for the same group replaces a pending one.
pub fn write_handoff(handoff_dir: &Path, handoff: &LightroomHandoff) -> io::Result<()> {
    fs::create_dir_all(handoff_dir)?;
    let temporary = handoff_dir.join(format!(".{}.tmp", handoff.request_id));
    if let Err(error) = fs::write(&temporary, handoff.encode()) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, handoff_dir.join(handoff.file_name())).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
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

#[tauri::command]
pub async fn get_lightroom_plugin(state: State<'_, AppState>) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let status = blocking(move || plugin_status(&NativeLightroomClassic, &handoff)).await?;
    Ok(LightroomPluginDto {
        status: status_dto(status),
    })
}

#[tauri::command]
pub async fn install_lightroom_plugin(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let status = blocking(move || {
        install_plugin(&NativeLightroomClassic, &handoff)
            .map(|()| plugin_status(&NativeLightroomClassic, &handoff))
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
    })?;
    Ok(LightroomPluginDto {
        status: status_dto(status),
    })
}

#[tauri::command]
pub async fn remove_lightroom_plugin(
    state: State<'_, AppState>,
) -> CommandResult<LightroomPluginDto> {
    let handoff = handoff_dir(&state.storage.data_dir);
    let status = blocking(move || {
        remove_plugin(&NativeLightroomClassic)
            .map(|()| plugin_status(&NativeLightroomClassic, &handoff))
    })
    .await?
    .map_err(|error| {
        tracing::warn!(kind = ?error.kind(), "Lightroom plug-in removal failed");
        "The plug-in could not be removed. Quit Lightroom Classic and try again.".to_owned()
    })?;
    Ok(LightroomPluginDto {
        status: status_dto(status),
    })
}

/// Send a group to Lightroom Classic and start it. Lightroom adds the
/// originals in place; nothing is copied.
#[tauri::command]
pub async fn open_group_in_lightroom(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<OpenedInLightroomDto> {
    let group_id = parse_id(&id)?;
    let handoff_folder = handoff_dir(&state.storage.data_dir);
    let installed = {
        let handoff_folder = handoff_folder.clone();
        blocking(move || plugin_status(&NativeLightroomClassic, &handoff_folder)).await?
    };
    match installed {
        PluginStatus::Installed => {}
        PluginStatus::Outdated => {
            return Err(
                "Update the Lightroom Classic plug-in in Settings, then restart Lightroom Classic."
                    .to_owned(),
            );
        }
        PluginStatus::Unsupported => {
            return Err("Lightroom Classic does not run on this system.".to_owned());
        }
        PluginStatus::NotDetected | PluginStatus::NotInstalled => {
            return Err("Install the Lightroom Classic plug-in in Settings first.".to_owned());
        }
    }
    let group = read(&state, move |reader| reader.group_handoff(group_id))
        .await
        .map_err(|_| "This group no longer exists.".to_owned())?;
    let (handoff, outcome) = build_handoff(group_id, group);
    if handoff.photos.is_empty() {
        return Err(
            "None of this group's images are available. Connect their folders and try again."
                .to_owned(),
        );
    }
    let launched = blocking(move || -> io::Result<bool> {
        write_handoff(&handoff_folder, &handoff)?;
        Ok(match NativeLightroomClassic.launch() {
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
        "The group could not be sent to Lightroom Classic.".to_owned()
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
    use mochi_platform::path_key;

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

        remove_plugin(&host).unwrap();
        assert_eq!(plugin_status(&host, &handoff), PluginStatus::NotInstalled);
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
        remove_plugin(&host).unwrap();
        assert!(plugin.join("Info.lua").is_file());
        remove_plugin(&FakeLightroom(None)).unwrap();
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
        let (handoff, outcome) = build_handoff(group_id, group);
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
