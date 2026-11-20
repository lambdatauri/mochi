//! Finding and starting LightCraft (ADR 0033).
//!
//! LightCraft is an open-source photo editor with its own catalog. Mochi
//! starts it with its local control channel enabled on a loopback port and
//! asks it to add a group's originals in place. Mochi never reads or writes
//! LightCraft's catalog files.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// LightCraft's program name on `PATH`.
#[cfg(windows)]
const PROGRAM: &str = "lightcraft.exe";
#[cfg(not(windows))]
const PROGRAM: &str = "lightcraft";

/// The installed LightCraft program, if any: `PATH` first, then where its
/// installers put it.
pub fn find_lightcraft() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name);
    on_path(env("PATH").as_deref(), PROGRAM)
        .into_iter()
        .chain(installed_locations(&env))
        .find(|path| path.is_absolute() && path.is_file())
}

/// Every `PATH` entry's `program`, in order.
fn on_path(path: Option<&OsStr>, program: &str) -> Vec<PathBuf> {
    path.map(|path| {
        std::env::split_paths(path)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(program))
            .collect()
    })
    .unwrap_or_default()
}

#[cfg(windows)]
fn installed_locations(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut found = windows_registered();
    found.extend(windows_defaults(env));
    found
}

#[cfg(target_os = "macos")]
fn installed_locations(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    macos_defaults(env)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn installed_locations(_env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    ["/usr/bin/lightcraft", "/usr/local/bin/lightcraft"]
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

#[cfg(any(windows, target_os = "macos", test))]
fn absolute(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    env(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The Windows installer registers `lightcraft.exe` under App Paths.
#[cfg(windows)]
fn windows_registered() -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    const APP_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\lightcraft.exe";
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|hive| {
            RegKey::predef(hive)
                .open_subkey(APP_PATH)
                .and_then(|key| key.get_value::<String, _>(""))
                .ok()
        })
        .map(|value| PathBuf::from(value.trim().trim_matches('"')))
        .collect()
}

#[cfg(any(windows, test))]
fn windows_defaults(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    // A per-machine install, then a per-user one.
    [
        absolute(env, "ProgramFiles"),
        absolute(env, "LOCALAPPDATA").map(|folder| folder.join("Programs")),
    ]
    .into_iter()
    .flatten()
    .map(|folder| folder.join("LightCraft").join("lightcraft.exe"))
    .collect()
}

#[cfg(any(target_os = "macos", test))]
fn macos_defaults(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let bundle = Path::new("LightCraft.app")
        .join("Contents")
        .join("MacOS")
        .join("LightCraft");
    let mut found = vec![Path::new("/Applications").join(&bundle)];
    if let Some(home) = absolute(env, "HOME") {
        found.push(home.join("Applications").join(bundle));
    }
    found
}

/// The folder name of the LightCraft library Mochi opens.
const LIBRARY_NAME: &str = "Mochi LightCraft Library";

/// The LightCraft library Mochi sends groups to, kept apart from the user's
/// own libraries: `Pictures/Mochi LightCraft Library` in the home folder.
pub fn lightcraft_library_dir() -> Option<PathBuf> {
    library_dir_in(&|name| std::env::var_os(name))
}

fn library_dir_in(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env(home)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|home| home.join("Pictures").join(LIBRARY_NAME))
}

/// Start LightCraft on `library`, without demo photos, with its control
/// channel on `127.0.0.1:port`. LightCraft is not a contained helper: it
/// keeps running after Mochi quits.
pub fn start_lightcraft(program: &Path, port: u16, library: &Path) -> io::Result<()> {
    let mut command = Command::new(program);
    command
        .arg("--library")
        .arg(library)
        .arg("--no-demo")
        .arg("--control")
        .arg(port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::wine_lightroom::without_appimage_environment(&mut command);
    let mut child = command.spawn()?;
    // Reap it when it exits so it never lingers as a zombie while Mochi runs.
    std::thread::Builder::new()
        .name("lightcraft-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_entries_are_searched_in_order_and_relative_ones_skipped() {
        let folders = if cfg!(windows) {
            OsString::from(r"C:\one;relative;C:\two")
        } else {
            OsString::from("/one:relative:/two")
        };
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        assert_eq!(
            on_path(Some(&folders), "lightcraft"),
            vec![
                Path::new(root).join("one").join("lightcraft"),
                Path::new(root).join("two").join("lightcraft"),
            ]
        );
        assert!(on_path(None, "lightcraft").is_empty());
    }

    #[test]
    fn mochis_library_is_kept_apart_in_pictures() {
        let home = if cfg!(windows) {
            r"C:\Users\ana"
        } else {
            "/home/ana"
        };
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        assert_eq!(
            library_dir_in(&|wanted| (wanted == name).then(|| home.into())),
            Some(
                Path::new(home)
                    .join("Pictures")
                    .join("Mochi LightCraft Library")
            )
        );
        assert_eq!(library_dir_in(&|_| Some("relative".into())), None);
        assert_eq!(library_dir_in(&|_| None), None);
    }

    #[test]
    fn installers_put_lightcraft_where_expected() {
        let home = if cfg!(windows) {
            r"C:\Users\ana"
        } else {
            "/Users/ana"
        };
        let env = |name: &str| match name {
            "HOME" => Some(home.into()),
            _ => None,
        };
        assert_eq!(
            macos_defaults(&env),
            vec![
                PathBuf::from("/Applications/LightCraft.app/Contents/MacOS/LightCraft"),
                Path::new(home)
                    .join("Applications")
                    .join("LightCraft.app/Contents/MacOS/LightCraft"),
            ]
        );
        assert!(windows_defaults(&|_| Some("relative".into())).is_empty());
    }
}
