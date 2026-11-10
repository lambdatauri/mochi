//! Where Lightroom Classic looks for plug-ins, and starting it (ADR 0030).
//!
//! Lightroom Classic loads every plug-in in its per-user `Modules` folder at
//! startup. Mochi installs its plug-in there only when the user asks, and
//! never reads or writes a Lightroom catalog. Lightroom Classic exists only
//! on Windows and macOS; elsewhere the native host reports it as
//! unavailable, and Linux can use Lightroom under Wine (`wine_lightroom`).

#[cfg(any(windows, target_os = "macos", test))]
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::display_path;

/// The macOS bundle identifier every Lightroom Classic release has kept.
#[cfg(any(target_os = "macos", test))]
const MAC_BUNDLE_ID: &str = "com.adobe.LightroomClassicCC7";

/// Lightroom Classic as seen from this computer.
pub trait LightroomClassicHost: Send + Sync {
    /// Lightroom's per-user folder of plug-ins loaded at startup, or `None`
    /// where Lightroom Classic does not run. The folder's parent exists once
    /// Lightroom Classic has run for this user; the folder itself may not.
    fn modules_dir(&self) -> Option<PathBuf>;

    /// Start Lightroom Classic, or bring the running one forward. Fails with
    /// [`io::ErrorKind::NotFound`] when it is not installed.
    fn launch(&self) -> io::Result<()>;

    /// Every name Lightroom Classic may know `path` by, preferred first;
    /// empty when it cannot reach it. Natively that is the one path people
    /// see, without the Windows verbatim prefix `canonicalize` adds. Under
    /// Wine a file can be reached through several drive letters, and which
    /// ones exist can change between sessions.
    fn lightroom_paths(&self, path: &Path) -> Vec<String> {
        path.to_str()
            .map(|_| display_path(path))
            .into_iter()
            .collect()
    }

    /// The name Lightroom Classic should use for `path`.
    fn lightroom_path(&self, path: &Path) -> Option<String> {
        self.lightroom_paths(path).into_iter().next()
    }
}

/// The host's installed Lightroom Classic.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeLightroomClassic;

impl LightroomClassicHost for NativeLightroomClassic {
    fn modules_dir(&self) -> Option<PathBuf> {
        let env = |name: &str| std::env::var_os(name);
        #[cfg(windows)]
        return windows_modules_dir(&env);
        #[cfg(target_os = "macos")]
        return macos_modules_dir(&env);
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = env;
            None
        }
    }

    fn launch(&self) -> io::Result<()> {
        #[cfg(windows)]
        {
            let program = windows_executable().ok_or_else(not_installed)?;
            // Lightroom is not a contained helper: it must outlive Mochi.
            std::process::Command::new(program).spawn().map(drop)
        }
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("/usr/bin/open")
                .args(["-b", MAC_BUNDLE_ID])
                .output()?;
            if output.status.success() {
                Ok(())
            } else {
                Err(not_installed())
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Lightroom Classic does not run on this system",
        ))
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn not_installed() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "Lightroom Classic is not installed",
    )
}

#[cfg(any(windows, target_os = "macos", test))]
fn absolute(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    env(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(any(windows, test))]
fn windows_modules_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(
        absolute(env, "APPDATA")?
            .join("Adobe")
            .join("Lightroom")
            .join("Modules"),
    )
}

#[cfg(any(target_os = "macos", test))]
fn macos_modules_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(
        absolute(env, "HOME")?
            .join("Library")
            .join("Application Support")
            .join("Adobe")
            .join("Lightroom")
            .join("Modules"),
    )
}

/// The installer registers `Lightroom.exe` under App Paths; fall back to the
/// default install folder.
#[cfg(windows)]
fn windows_executable() -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    const APP_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\Lightroom.exe";
    let registered = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|hive| {
            RegKey::predef(hive)
                .open_subkey(APP_PATH)
                .and_then(|key| key.get_value::<String, _>(""))
                .ok()
        })
        .map(|value| PathBuf::from(value.trim().trim_matches('"')));
    let default = absolute(&|name| std::env::var_os(name), "ProgramFiles").map(|folder| {
        folder
            .join("Adobe")
            .join("Adobe Lightroom Classic")
            .join("Lightroom.exe")
    });
    registered
        .chain(default)
        .find(|path| path.is_absolute() && path.is_file())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn modules_folders_follow_adobe_layout() {
        // Absolute on the host running the test.
        let roaming = if cfg!(windows) {
            r"C:\Users\ana\AppData\Roaming"
        } else {
            "/Users/ana/AppData/Roaming"
        };
        let env = |name: &str| match name {
            "APPDATA" => Some(roaming.into()),
            "HOME" => Some("/Users/ana".into()),
            _ => None,
        };
        assert_eq!(
            windows_modules_dir(&env),
            Some(
                PathBuf::from(roaming)
                    .join("Adobe")
                    .join("Lightroom")
                    .join("Modules")
            )
        );
        assert_eq!(
            macos_modules_dir(&env),
            Some(PathBuf::from(
                "/Users/ana/Library/Application Support/Adobe/Lightroom/Modules"
            ))
        );
        assert_eq!(MAC_BUNDLE_ID, "com.adobe.LightroomClassicCC7");
    }

    #[test]
    fn missing_or_relative_variables_give_no_folder() {
        assert_eq!(macos_modules_dir(&|_| None), None);
        assert_eq!(macos_modules_dir(&|_| Some("".into())), None);
        assert_eq!(macos_modules_dir(&|_| Some("relative".into())), None);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn unsupported_systems_report_no_lightroom() {
        assert_eq!(NativeLightroomClassic.modules_dir(), None);
        assert_eq!(
            NativeLightroomClassic.launch().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
