//! Opening images in pixel editors: Adobe Photoshop and PhotoCraft (ADR 0039).
//!
//! These editors have no catalog, so Mochi hands them the original files to
//! open, the same as a file manager's "Open with". Mochi never writes to the
//! files; anything saved there is the editor's doing and the user's choice.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::wine_lightroom::{app_shortcuts, without_appimage_environment};

/// A pixel editor Mochi can open images in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PixelEditor {
    Photoshop,
    PhotoCraft,
}

impl PixelEditor {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Photoshop => "Photoshop",
            Self::PhotoCraft => "PhotoCraft",
        }
    }

    /// Whether the editor opens camera RAW files itself. Photoshop does,
    /// through Camera Raw; PhotoCraft reads developed formats only.
    #[must_use]
    pub const fn opens_raw(self) -> bool {
        matches!(self, Self::Photoshop)
    }
}

/// How an installed editor is started.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditorLauncher {
    /// A program run with the files as arguments.
    Program(PathBuf),
    /// A macOS application bundle, opened with `open -a`.
    MacApp(PathBuf),
    /// A Linux desktop shortcut that runs the Windows editor under Wine,
    /// started with `gio launch`. Its launcher turns Linux paths into
    /// Windows ones, as it does for files opened from the file manager.
    Shortcut(PathBuf),
}

/// The installed `editor`, if any.
#[must_use]
pub fn find_editor(editor: PixelEditor) -> Option<EditorLauncher> {
    let env = |name: &str| std::env::var_os(name);
    match editor {
        PixelEditor::PhotoCraft => find_photocraft(&env),
        PixelEditor::Photoshop => find_photoshop(&env),
    }
}

/// Open `files` in the editor. The editor is not a contained helper: it
/// keeps running after Mochi quits.
pub fn open_in_editor(launcher: &EditorLauncher, files: &[PathBuf]) -> io::Result<()> {
    let mut command = match launcher {
        EditorLauncher::Program(program) => {
            let mut command = Command::new(program);
            command.args(files);
            command
        }
        EditorLauncher::MacApp(bundle) => {
            let mut command = Command::new("open");
            command.arg("-a").arg(bundle).args(files);
            command
        }
        EditorLauncher::Shortcut(shortcut) => {
            let mut command = Command::new("gio");
            command.arg("launch").arg(shortcut).args(files);
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    without_appimage_environment(&mut command);
    let mut child = command.spawn()?;
    // Reap it when it exits so it never lingers as a zombie while Mochi runs.
    std::thread::Builder::new()
        .name("editor-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        })
        .map(drop)
}

fn absolute(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    env(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn on_path(path: Option<&OsStr>, program: &str) -> Vec<PathBuf> {
    path.map(|path| {
        std::env::split_paths(path)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(program))
            .collect()
    })
    .unwrap_or_default()
}

fn find_photocraft(env: &dyn Fn(&str) -> Option<OsString>) -> Option<EditorLauncher> {
    let program = if cfg!(windows) {
        "photocraft.exe"
    } else {
        "photocraft"
    };
    let mut candidates = on_path(env("PATH").as_deref(), program);
    if cfg!(windows) {
        candidates.extend(
            [
                absolute(env, "ProgramFiles"),
                absolute(env, "LOCALAPPDATA").map(|folder| folder.join("Programs")),
            ]
            .into_iter()
            .flatten()
            .map(|folder| folder.join("PhotoCraft").join("photocraft.exe")),
        );
    } else if cfg!(target_os = "macos") {
        let bundle = Path::new("PhotoCraft.app");
        let mut bundles = vec![Path::new("/Applications").join(bundle)];
        if let Some(home) = absolute(env, "HOME") {
            bundles.push(home.join("Applications").join(bundle));
        }
        if let Some(found) = bundles.into_iter().find(|path| path.is_dir()) {
            return Some(EditorLauncher::MacApp(found));
        }
    } else {
        candidates.extend(["/usr/bin/photocraft", "/usr/local/bin/photocraft"].map(PathBuf::from));
    }
    candidates
        .into_iter()
        .find(|path| path.is_absolute() && path.is_file())
        .map(EditorLauncher::Program)
}

fn find_photoshop(env: &dyn Fn(&str) -> Option<OsString>) -> Option<EditorLauncher> {
    if cfg!(windows) {
        windows_photoshop(env).map(EditorLauncher::Program)
    } else if cfg!(target_os = "macos") {
        newest_in(Path::new("/Applications"), "Adobe Photoshop")
            .and_then(|folder| newest_in(&folder, "Adobe Photoshop"))
            .filter(|bundle| bundle.extension() == Some(OsStr::new("app")))
            .map(EditorLauncher::MacApp)
    } else {
        // Only a shortcut that runs Photoshop in a Wine prefix counts; the
        // first one, user's menu before the system's.
        app_shortcuts("photoshop")
            .into_iter()
            .find(|shortcut| shortcut.prefix.is_some())
            .map(|shortcut| EditorLauncher::Shortcut(shortcut.path))
    }
}

/// The entry of `folder` whose name starts with `prefix` and sorts last,
/// such as the newest `Adobe Photoshop 2026` beside `2025`.
fn newest_in(folder: &Path, prefix: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.pop()
}

fn windows_photoshop(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    windows_registered("Photoshop.exe")
        .into_iter()
        .chain(
            absolute(env, "ProgramFiles")
                .and_then(|folder| newest_in(&folder.join("Adobe"), "Adobe Photoshop"))
                .map(|folder| folder.join("Photoshop.exe")),
        )
        .find(|path| path.is_absolute() && path.is_file())
}

#[cfg(windows)]
fn windows_registered(program: &str) -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{program}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|hive| {
            RegKey::predef(hive)
                .open_subkey(&key)
                .and_then(|key| key.get_value::<String, _>(""))
                .ok()
        })
        .map(|value| PathBuf::from(value.trim().trim_matches('"')))
        .collect()
}

#[cfg(not(windows))]
fn windows_registered(_program: &str) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_version_folder_is_chosen() {
        let folder = tempfile::tempdir().unwrap();
        for name in [
            "Adobe Photoshop 2025",
            "Adobe Photoshop 2026",
            "Adobe Lightroom Classic",
        ] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        assert_eq!(
            newest_in(folder.path(), "Adobe Photoshop"),
            Some(folder.path().join("Adobe Photoshop 2026"))
        );
        assert_eq!(newest_in(folder.path(), "Adobe Illustrator"), None);
    }

    #[cfg(unix)]
    #[test]
    fn photocraft_is_found_on_path() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("photocraft");
        fs::write(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let path = folder.path().as_os_str().to_owned();
        let env = move |name: &str| (name == "PATH").then(|| path.clone());
        assert_eq!(
            find_photocraft(&env),
            Some(EditorLauncher::Program(program))
        );
    }

    #[test]
    fn only_photoshop_opens_raw() {
        assert!(PixelEditor::Photoshop.opens_raw());
        assert!(!PixelEditor::PhotoCraft.opens_raw());
    }
}
