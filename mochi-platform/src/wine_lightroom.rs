//! Lightroom Classic running under Wine on Linux (ADR 0030).
//!
//! Adobe does not make Lightroom Classic for Linux, but people run the
//! Windows release in a Wine prefix. When the user points Mochi at that
//! prefix, Mochi installs its plug-in in the prefix's copy of Lightroom's
//! `Modules` folder, names files the way Wine's drive letters show them, and
//! starts Lightroom through its desktop shortcut, the same as the
//! application menu does. Mochi never runs Wine itself.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::lightroom::LightroomClassicHost;

/// Lightroom Classic in a Wine prefix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WineLightroomClassic {
    prefix: PathBuf,
    shortcut: Option<PathBuf>,
}

impl WineLightroomClassic {
    /// `prefix` is the folder holding `drive_c` and `dosdevices`; `shortcut`
    /// the `.desktop` file that starts Lightroom, if one was found.
    #[must_use]
    pub fn new(prefix: PathBuf, shortcut: Option<PathBuf>) -> Self {
        Self { prefix, shortcut }
    }

    /// The Windows user folder Lightroom uses: the one where Lightroom has
    /// already run, else the one named after this user.
    fn user_dir(&self) -> Option<PathBuf> {
        let users = self.prefix.join("drive_c").join("users");
        let mut candidates: Vec<PathBuf> = fs::read_dir(&users)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != "Public")
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        candidates.sort();
        let used = candidates.iter().find(|user| {
            user.join("AppData")
                .join("Roaming")
                .join("Adobe")
                .join("Lightroom")
                .is_dir()
        });
        used.cloned().or_else(|| {
            let me = std::env::var_os("USER")?;
            candidates
                .into_iter()
                .find(|user| user.file_name() == Some(me.as_os_str()))
        })
    }
}

impl LightroomClassicHost for WineLightroomClassic {
    fn modules_dir(&self) -> Option<PathBuf> {
        let user = self
            .user_dir()
            .unwrap_or_else(|| self.prefix.join("drive_c").join("users").join("_"));
        Some(
            user.join("AppData")
                .join("Roaming")
                .join("Adobe")
                .join("Lightroom")
                .join("Modules"),
        )
    }

    fn launch(&self) -> io::Result<()> {
        let shortcut = self.shortcut.as_deref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no Lightroom Classic shortcut")
        })?;
        let launched = desktop_launch("gio", &[OsStr::new("launch"), shortcut.as_os_str()]);
        match launched {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let id = shortcut.file_stem().unwrap_or_default();
                desktop_launch("gtk-launch", &[id])
            }
            other => other,
        }
    }

    fn lightroom_paths(&self, path: &Path) -> Vec<String> {
        wine_paths(&drives(&self.prefix), path)
    }
}

/// Runs a desktop launcher. Lightroom outlives Mochi, and inside Mochi's
/// AppImage the launcher must not inherit the bundled libraries.
fn desktop_launch(program: &str, args: &[&OsStr]) -> io::Result<()> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    without_appimage_environment(&mut command);
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{program} could not start Lightroom"
        )))
    }
}

/// Inside Mochi's AppImage, keep a program Mochi starts from inheriting the
/// bundled libraries.
pub(crate) fn without_appimage_environment(command: &mut Command) {
    if std::env::var_os("APPIMAGE").is_some() {
        for name in APPIMAGE_ENVIRONMENT {
            command.env_remove(name);
        }
    }
}

/// Variables an AppImage sets for its own bundled libraries.
const APPIMAGE_ENVIRONMENT: &[&str] = &[
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "GDK_PIXBUF_MODULE_FILE",
    "GDK_PIXBUF_MODULEDIR",
    "GIO_MODULE_DIR",
    "GIO_EXTRA_MODULES",
    "GSETTINGS_SCHEMA_DIR",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "PYTHONHOME",
    "PYTHONPATH",
    "PERLLIB",
    "QT_PLUGIN_PATH",
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
];

/// Wine's drive letters in a prefix and the folders they show.
fn drives(prefix: &Path) -> Vec<(char, PathBuf)> {
    let devices = prefix.join("dosdevices");
    let Ok(entries) = fs::read_dir(&devices) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let mut chars = name.chars();
            let letter = chars.next()?.to_ascii_uppercase();
            if !letter.is_ascii_alphabetic() || chars.as_str() != ":" {
                return None;
            }
            let target = fs::read_link(entry.path()).ok()?;
            let target = fs::canonicalize(devices.join(target)).ok()?;
            Some((letter, target))
        })
        .collect()
}

/// `path` as Wine shows it through each drive letter that reaches it, the
/// closest first: a USB drive mapped to `E:` is `E:\…` before `Z:\…`.
fn wine_paths(drives: &[(char, PathBuf)], path: &Path) -> Vec<String> {
    let mut reaching: Vec<(usize, char, &Path)> = drives
        .iter()
        .filter_map(|(letter, root)| {
            Some((
                root.components().count(),
                *letter,
                path.strip_prefix(root).ok()?,
            ))
        })
        .collect();
    reaching.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    reaching
        .into_iter()
        .filter_map(|(_, letter, rest)| wine_name(letter, rest))
        .collect()
}

fn wine_name(letter: char, rest: &Path) -> Option<String> {
    let mut text = format!("{letter}:");
    for component in rest.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        let name = name.to_str()?;
        // Windows cannot name these; Wine would read a different file.
        if name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
            return None;
        }
        text.push('\\');
        text.push_str(name);
    }
    if text.len() == 2 {
        text.push('\\');
    }
    Some(text)
}

/// A desktop shortcut that starts Lightroom Classic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightroomShortcut {
    pub path: PathBuf,
    pub name: String,
    /// The Wine prefix its command names, when it names one Mochi can use.
    pub prefix: Option<PathBuf>,
    /// The Wine launcher its command runs, such as Neutron or Bottles, for
    /// naming it to the user; "Wine" when no known launcher is named.
    pub launcher: String,
}

/// Lightroom shortcuts in the user's and the system's application menus,
/// the user's first.
#[must_use]
pub fn lightroom_shortcuts() -> Vec<LightroomShortcut> {
    app_shortcuts("lightroom")
}

/// Shortcuts whose name contains `keyword` (lowercase) in the user's and the
/// system's application menus, the user's first.
pub(crate) fn app_shortcuts(keyword: &str) -> Vec<LightroomShortcut> {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = env("HOME").map(PathBuf::from);
    let data_home = env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".local").join("share")));
    let data_dirs = env("XDG_DATA_DIRS")
        .map(|dirs| std::env::split_paths(&dirs).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["/usr/local/share".into(), "/usr/share".into()]);
    let mut found = Vec::new();
    for dir in data_home.into_iter().chain(data_dirs) {
        let Ok(entries) = fs::read_dir(dir.join("applications")) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension() == Some(OsStr::new("desktop")))
            .collect();
        paths.sort();
        for path in paths {
            if let Some(shortcut) = fs::read_to_string(&path)
                .ok()
                .and_then(|text| parse_named_shortcut(&path, &text, keyword))
            {
                found.push(shortcut);
            }
        }
    }
    found
}

#[cfg(test)]
fn parse_shortcut(path: &Path, text: &str) -> Option<LightroomShortcut> {
    parse_named_shortcut(path, text, "lightroom")
}

fn parse_named_shortcut(path: &Path, text: &str, keyword: &str) -> Option<LightroomShortcut> {
    let mut in_entry = false;
    let (mut name, mut exec, mut hidden) = (None, None, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(value) = line.strip_prefix("Name=") {
            name = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("Exec=") {
            exec = Some(value.to_owned());
        } else if line == "Hidden=true" {
            hidden = true;
        }
    }
    let name = name?;
    if hidden || !name.to_lowercase().contains(keyword) {
        return None;
    }
    let prefix = exec
        .as_deref()
        .and_then(prefix_in_command)
        .filter(|prefix| is_wine_prefix(prefix));
    let launcher = exec
        .as_deref()
        .map_or("Wine", launcher_in_command)
        .to_owned();
    Some(LightroomShortcut {
        path: path.to_owned(),
        name,
        prefix,
        launcher,
    })
}

/// The launcher a shortcut's command runs, past `env` and its variables.
fn launcher_in_command(exec: &str) -> &'static str {
    let program = exec
        .split_whitespace()
        .find(|word| *word != "env" && !word.contains('=') && !word.starts_with('-'))
        .unwrap_or_default();
    let program = program
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    match program.as_str() {
        "neutron" => "Neutron",
        "bottles-cli" | "bottles" => "Bottles",
        "lutris" => "Lutris",
        "flatpak" if exec.contains("com.usebottles.bottles") => "Bottles",
        "flatpak" if exec.contains("net.lutris.Lutris") => "Lutris",
        _ => "Wine",
    }
}

/// The prefix a launcher command names with `WINEPREFIX=` or `--prefix`.
fn prefix_in_command(exec: &str) -> Option<PathBuf> {
    let words: Vec<&str> = exec.split_whitespace().collect();
    words.iter().enumerate().find_map(|(index, word)| {
        let value = word
            .strip_prefix("WINEPREFIX=")
            .or_else(|| word.strip_prefix("--prefix="))
            .or_else(|| (*word == "--prefix").then(|| words.get(index + 1).copied())?)?;
        let path = PathBuf::from(value.trim_matches(['"', '\'']));
        path.is_absolute().then_some(path)
    })
}

/// Whether `folder` looks like a Wine prefix.
#[must_use]
pub fn is_wine_prefix(folder: &Path) -> bool {
    folder.join("drive_c").is_dir() && folder.join("dosdevices").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix(root: &Path) -> PathBuf {
        let prefix = root.join("prefix");
        fs::create_dir_all(prefix.join("drive_c").join("users").join("Public")).unwrap();
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        prefix
    }

    #[cfg(unix)]
    #[test]
    fn paths_use_the_closest_drive_letter() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let prefix = prefix(&root);
        let usb = root.join("media").join("USB");
        fs::create_dir_all(&usb).unwrap();
        let devices = prefix.join("dosdevices");
        std::os::unix::fs::symlink("../drive_c", devices.join("c:")).unwrap();
        std::os::unix::fs::symlink("/", devices.join("z:")).unwrap();
        std::os::unix::fs::symlink(&usb, devices.join("e:")).unwrap();
        std::os::unix::fs::symlink("/dev/sda", devices.join("e::")).unwrap();
        let host = WineLightroomClassic::new(prefix.clone(), None);

        assert_eq!(
            host.lightroom_path(&usb.join("2026").join("DSC0001.ARW"))
                .as_deref(),
            Some(r"E:\2026\DSC0001.ARW")
        );
        assert_eq!(host.lightroom_path(&usb).as_deref(), Some(r"E:\"));
        let elsewhere = root.join("photos").join("ñandú.NEF");
        let mut expected = String::from("Z:");
        for part in elsewhere.components().skip(1) {
            expected.push('\\');
            expected.push_str(part.as_os_str().to_str().unwrap());
        }
        assert_eq!(host.lightroom_path(&elsewhere), Some(expected));
        assert_eq!(
            host.lightroom_path(&prefix.join("drive_c").join("x.dng"))
                .as_deref(),
            Some(r"C:\x.dng")
        );
        assert_eq!(host.lightroom_path(&usb.join("a:b.cr3")), None);
    }

    #[test]
    fn paths_outside_every_drive_are_unreachable() {
        let drives = vec![('E', PathBuf::from("/media/usb"))];
        assert!(wine_paths(&drives, Path::new("/home/ana/a.cr3")).is_empty());
        assert_eq!(
            wine_paths(&drives, Path::new("/media/usb/a.cr3")),
            vec![r"E:\a.cr3".to_owned()]
        );
    }

    #[test]
    fn plug_ins_go_to_the_user_folder_lightroom_uses() {
        let root = tempfile::tempdir().unwrap();
        let prefix = prefix(root.path());
        let users = prefix.join("drive_c").join("users");
        fs::create_dir_all(users.join("aaa")).unwrap();
        let roaming = users.join("ana").join("AppData").join("Roaming");
        fs::create_dir_all(roaming.join("Adobe").join("Lightroom")).unwrap();
        let host = WineLightroomClassic::new(prefix, None);
        assert_eq!(
            host.modules_dir(),
            Some(roaming.join("Adobe").join("Lightroom").join("Modules"))
        );
        assert_eq!(host.launch().unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_prefix_where_lightroom_never_ran_is_not_detected_yet() {
        let root = tempfile::tempdir().unwrap();
        let host = WineLightroomClassic::new(prefix(root.path()), None);
        let modules = host.modules_dir().unwrap();
        assert!(!modules.parent().unwrap().exists());
    }

    #[test]
    fn shortcuts_name_lightroom_and_their_prefix() {
        let root = tempfile::tempdir().unwrap();
        let prefix = prefix(root.path());
        let neutron = format!(
            "[Desktop Entry]\nType=Application\nName=Lightroom Classic\n\
             Exec=env NEUTRON_WINE_VERSION=11 neutron launch lightroom --prefix {} %f\n\
             [Desktop Action New]\nName=Other\n",
            prefix.display()
        );
        let shortcut = parse_shortcut(Path::new("/a/lr.desktop"), &neutron).unwrap();
        assert_eq!(shortcut.name, "Lightroom Classic");
        assert_eq!(shortcut.prefix.as_deref(), Some(prefix.as_path()));
        assert_eq!(shortcut.launcher, "Neutron");

        let wine = format!(
            "[Desktop Entry]\nName=Adobe Lightroom\nExec=env WINEPREFIX=\"{}\" wine Lightroom.exe\n",
            prefix.display()
        );
        let plain = parse_shortcut(Path::new("/a/b.desktop"), &wine).unwrap();
        assert_eq!(plain.prefix.as_deref(), Some(prefix.as_path()));
        assert_eq!(plain.launcher, "Wine");
        assert_eq!(
            launcher_in_command(
                "flatpak run --command=bottles-cli com.usebottles.bottles run -p LR"
            ),
            "Bottles"
        );
        assert_eq!(
            launcher_in_command("/usr/bin/lutris lutris:rungame/lightroom"),
            "Lutris"
        );
        let no_prefix = "[Desktop Entry]\nName=Lightroom\nExec=lightroom --prefix /nowhere\n";
        assert_eq!(
            parse_shortcut(Path::new("/a/c.desktop"), no_prefix)
                .unwrap()
                .prefix,
            None
        );
        assert!(
            parse_shortcut(
                Path::new("/a/d.desktop"),
                "[Desktop Entry]\nName=Darktable\n"
            )
            .is_none()
        );
        assert!(
            parse_shortcut(
                Path::new("/a/e.desktop"),
                "[Desktop Entry]\nName=Lightroom\nHidden=true\n"
            )
            .is_none()
        );
        assert!(is_wine_prefix(&prefix));
        assert!(!is_wine_prefix(root.path()));
    }
}
