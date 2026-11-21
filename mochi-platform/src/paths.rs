//! Native path encoding, source-root comparison, and per-user directories.

use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

use mochi_core::{PathCodec, PathKey, PlatformPaths};
use thiserror::Error;

/// Leading byte of a [`PathKey`] naming its encoding, so a database copied
/// between platforms fails loudly instead of resolving to the wrong path.
#[cfg(unix)]
const UNIX_BYTES_TAG: u8 = 1;
#[cfg(windows)]
const WINDOWS_UTF16LE_TAG: u8 = 2;

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum PathKeyError {
    #[error("path key is empty")]
    Empty,
    #[error("path key encoding {tag} does not belong to this platform")]
    ForeignEncoding { tag: u8 },
    #[error("path key is not valid UTF-16LE")]
    MalformedUtf16,
}

/// Encode a native path losslessly: raw bytes on Unix, UTF-16 code units on
/// Windows. Unpaired surrogates and non-UTF-8 bytes survive the round trip.
#[must_use]
pub fn path_key(path: &Path) -> PathKey {
    PathKey::from_bytes(encode_native(path))
}

pub fn path_from_key(key: &PathKey) -> Result<PathBuf, PathKeyError> {
    let (&tag, body) = key.as_bytes().split_first().ok_or(PathKeyError::Empty)?;
    decode_native(tag, body)
}

#[cfg(unix)]
fn encode_native(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    let mut key = Vec::with_capacity(bytes.len() + 1);
    key.push(UNIX_BYTES_TAG);
    key.extend_from_slice(bytes);
    key
}

#[cfg(windows)]
fn encode_native(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    let mut key = vec![WINDOWS_UTF16LE_TAG];
    for unit in path.as_os_str().encode_wide() {
        key.extend_from_slice(&unit.to_le_bytes());
    }
    key
}

#[cfg(unix)]
fn decode_native(tag: u8, body: &[u8]) -> Result<PathBuf, PathKeyError> {
    use std::os::unix::ffi::OsStringExt;

    match tag {
        UNIX_BYTES_TAG => Ok(PathBuf::from(OsString::from_vec(body.to_vec()))),
        other => Err(PathKeyError::ForeignEncoding { tag: other }),
    }
}

#[cfg(windows)]
fn decode_native(tag: u8, body: &[u8]) -> Result<PathBuf, PathKeyError> {
    use std::os::windows::ffi::OsStringExt;

    if tag != WINDOWS_UTF16LE_TAG {
        return Err(PathKeyError::ForeignEncoding { tag });
    }
    if body.len() % 2 != 0 {
        return Err(PathKeyError::MalformedUtf16);
    }
    let units: Vec<u16> = body
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok(PathBuf::from(OsString::from_wide(&units)))
}

/// Re-encode a path key written on another platform for this one, as when
/// a library is imported from another computer (ADR 0036). Unix keys are
/// UTF-8 text with `/` separators there; Windows keys are UTF-16 with `\`.
/// Without `lossy`, a path this platform cannot name exactly returns `None`;
/// with it, unnameable characters become U+FFFD. A key already in this
/// platform's encoding is returned unchanged.
#[must_use]
pub fn key_for_this_platform(key: &PathKey, lossy: bool) -> Option<PathKey> {
    const UNIX: u8 = 1;
    const WINDOWS: u8 = 2;
    let (&tag, body) = key.as_bytes().split_first()?;
    let native = if cfg!(windows) { WINDOWS } else { UNIX };
    if tag == native {
        return Some(key.clone());
    }
    let text = match tag {
        UNIX => match std::str::from_utf8(body) {
            Ok(text) => text.to_owned(),
            Err(_) if lossy => String::from_utf8_lossy(body).into_owned(),
            Err(_) => return None,
        },
        WINDOWS => {
            if body.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = body
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            match String::from_utf16(&units) {
                Ok(text) => text,
                Err(_) if lossy => String::from_utf16_lossy(&units),
                Err(_) => return None,
            }
        }
        _ => return None,
    };
    let mut converted = vec![native];
    if native == WINDOWS {
        // `\` cannot appear in a Windows name, so a Unix name holding it
        // has no exact Windows spelling.
        if text.contains('\\') && !lossy {
            return None;
        }
        for unit in text
            .replace('\\', "\u{fffd}")
            .replace('/', "\\")
            .encode_utf16()
        {
            converted.extend_from_slice(&unit.to_le_bytes());
        }
    } else {
        converted.extend_from_slice(text.replace('\\', "/").as_bytes());
    }
    Some(PathKey::from_bytes(converted))
}

/// [`PathCodec`] over [`path_key`] and [`path_from_key`].
#[derive(Clone, Copy, Debug, Default)]
pub struct NativePathCodec;

impl PathCodec for NativePathCodec {
    type Error = PathKeyError;

    fn encode(&self, path: &Path) -> PathKey {
        path_key(path)
    }

    fn decode(&self, key: &PathKey) -> Result<PathBuf, PathKeyError> {
        path_from_key(key)
    }
}

/// A path for people to read. Windows verbatim prefixes from
/// `canonicalize` (`\\?\C:\…`, `\\?\UNC\server\…`) are dropped; the
/// persisted key keeps the canonical form.
#[must_use]
pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

/// How path components compare when deciding whether roots overlap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaseSensitivity {
    Sensitive,
    Insensitive,
}

impl CaseSensitivity {
    /// Windows and macOS volumes are case-insensitive by default. Assuming so
    /// can only reject more overlaps, never count one file twice.
    #[must_use]
    pub const fn assumed_for_host() -> Self {
        if cfg!(any(windows, target_os = "macos")) {
            Self::Insensitive
        } else {
            Self::Sensitive
        }
    }
}

/// Whether one canonical absolute root equals or contains the other. Callers
/// canonicalize first so symbolic links and `..` cannot hide an overlap.
///
/// Insensitive comparison folds a lossy Unicode form; distinct non-Unicode
/// names may compare equal, which errs toward rejecting an overlap.
#[must_use]
pub fn roots_overlap(first: &Path, second: &Path, case: CaseSensitivity) -> bool {
    is_within(first, second, case) || is_within(second, first, case)
}

/// Whether `path` equals `ancestor` or lies beneath it, component by component.
#[must_use]
pub fn is_within(path: &Path, ancestor: &Path, case: CaseSensitivity) -> bool {
    let mut path = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    ancestor
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .all(|expected| {
            path.next()
                .is_some_and(|actual| components_equal(actual, expected, case))
        })
}

fn components_equal(first: Component<'_>, second: Component<'_>, case: CaseSensitivity) -> bool {
    match case {
        CaseSensitivity::Sensitive => first == second,
        CaseSensitivity::Insensitive => {
            first.as_os_str().to_string_lossy().to_lowercase()
                == second.as_os_str().to_string_lossy().to_lowercase()
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum PlatformPathsError {
    #[error("environment variable {0} is not set")]
    MissingVariable(&'static str),
    #[error("environment variable {0} is not an absolute path")]
    RelativeVariable(&'static str),
    #[error("this operating system has no application directory layout")]
    UnsupportedOs,
}

/// Application directories for the current user (implementation plan §2.3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativePlatformPaths {
    data: PathBuf,
    cache: PathBuf,
    logs: PathBuf,
    /// The current layout, when these are an older name's folders.
    newer: Option<Box<NativePlatformPaths>>,
}

/// Folder names the app has used, newest first. Mochi was called Loupe;
/// an existing Loupe library keeps working from its original folders.
const APP_FOLDERS: [&str; 2] = ["Mochi", "Loupe"];

impl NativePlatformPaths {
    pub fn from_environment() -> Result<Self, PlatformPathsError> {
        Self::resolve(&|name| std::env::var_os(name), &Path::exists)
    }

    /// The newest layout, unless only an older one already holds data.
    fn resolve(
        env: &dyn Fn(&str) -> Option<OsString>,
        exists: &dyn Fn(&Path) -> bool,
    ) -> Result<Self, PlatformPathsError> {
        let current = Self::layout(env, APP_FOLDERS[0])?;
        if exists(&current.data) {
            return Ok(current);
        }
        for folder in &APP_FOLDERS[1..] {
            let legacy = Self::layout(env, folder)?;
            if exists(&legacy.data) {
                return Ok(Self {
                    newer: Some(Box::new(current)),
                    ..legacy
                });
            }
        }
        Ok(current)
    }

    #[cfg(windows)]
    fn layout(
        env: &dyn Fn(&str) -> Option<OsString>,
        folder: &str,
    ) -> Result<Self, PlatformPathsError> {
        let local = absolute_variable(env, "LOCALAPPDATA")?.join(folder);
        Ok(Self {
            data: local.join("Data"),
            cache: local.join("Cache"),
            logs: local.join("Logs"),
            newer: None,
        })
    }

    #[cfg(target_os = "macos")]
    fn layout(
        env: &dyn Fn(&str) -> Option<OsString>,
        folder: &str,
    ) -> Result<Self, PlatformPathsError> {
        macos_layout(env, folder)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn layout(
        env: &dyn Fn(&str) -> Option<OsString>,
        folder: &str,
    ) -> Result<Self, PlatformPathsError> {
        xdg_layout(env, folder)
    }

    #[cfg(not(any(windows, unix)))]
    fn layout(
        _env: &dyn Fn(&str) -> Option<OsString>,
        _folder: &str,
    ) -> Result<Self, PlatformPathsError> {
        Err(PlatformPathsError::UnsupportedOs)
    }
}

impl NativePlatformPaths {
    /// A layout under `root`, shaped like the XDG one, for other crates' tests.
    #[doc(hidden)]
    #[must_use]
    pub fn for_tests(root: &Path, folder: &str, newer: Option<NativePlatformPaths>) -> Self {
        Self {
            data: root.join("share").join(folder),
            cache: root.join("cache").join(folder),
            logs: root.join("state").join(folder),
            newer: newer.map(Box::new),
        }
    }

    /// The current layout these older folders would be renamed to, or `None`
    /// when the current folders are in use.
    #[must_use]
    pub fn newer(&self) -> Option<&NativePlatformPaths> {
        self.newer.as_deref()
    }

    /// Rename these older folders to [`Self::newer`] and return the new
    /// layout. Each folder is renamed in place, so the move is atomic per
    /// folder; the data folder goes last because its presence decides which
    /// layout is used. When any rename fails, the folders already renamed
    /// are put back, so either every folder moves or none does. A current
    /// folder that already exists must be empty; it is replaced.
    pub fn rename_to_newer(&self) -> io::Result<NativePlatformPaths> {
        let Some(newer) = self.newer() else {
            return Err(io::Error::other("the current folders are already in use"));
        };
        let pairs = [
            (&self.cache, &newer.cache),
            (&self.logs, &newer.logs),
            (&self.data, &newer.data),
        ];
        let mut renamed: Vec<(&Path, &Path)> = Vec::new();
        for (from, to) in pairs {
            let present = from.exists();
            if let Err(error) = rename_folder(from, to) {
                for (from, to) in renamed.into_iter().rev() {
                    let _ = std::fs::rename(to, from);
                }
                return Err(error);
            }
            if present {
                renamed.push((from, to));
            }
        }
        // An older layout's parent folder named after the app, such as
        // `%LOCALAPPDATA%\Loupe`, is removed once it is empty.
        for from in [&self.cache, &self.logs, &self.data] {
            if let Some(parent) = from.parent()
                && APP_FOLDERS[1..]
                    .iter()
                    .any(|name| parent.file_name() == Some(name.as_ref()))
            {
                let _ = std::fs::remove_dir(parent);
            }
        }
        let mut paths = newer.clone();
        paths.newer = None;
        Ok(paths)
    }
}

/// Rename `from` to `to`. A missing `from` is left alone; an existing `to`
/// must be an empty folder.
fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    if to.exists() {
        std::fs::remove_dir(to)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(from, to)
}

impl PlatformPaths for NativePlatformPaths {
    fn data_dir(&self) -> &Path {
        &self.data
    }

    fn cache_dir(&self) -> &Path {
        &self.cache
    }

    fn logs_dir(&self) -> &Path {
        &self.logs
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn macos_layout(
    env: &dyn Fn(&str) -> Option<OsString>,
    folder: &str,
) -> Result<NativePlatformPaths, PlatformPathsError> {
    let library = absolute_variable(env, "HOME")?.join("Library");
    Ok(NativePlatformPaths {
        data: library.join("Application Support").join(folder),
        cache: library.join("Caches").join(folder),
        logs: library.join("Logs").join(folder),
        newer: None,
    })
}

/// XDG base directories. Unset, empty, or relative values fall back to the
/// specification's `$HOME` defaults.
#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
fn xdg_layout(
    env: &dyn Fn(&str) -> Option<OsString>,
    folder: &str,
) -> Result<NativePlatformPaths, PlatformPathsError> {
    let folder = folder.to_lowercase();
    let base = |variable: &'static str, fallback: &[&str]| match env(variable).map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(path),
        _ => Ok(fallback
            .iter()
            .fold(absolute_variable(env, "HOME")?, |path, part| {
                path.join(part)
            })),
    };
    Ok(NativePlatformPaths {
        data: base("XDG_DATA_HOME", &[".local", "share"])?.join(&folder),
        cache: base("XDG_CACHE_HOME", &[".cache"])?.join(&folder),
        logs: base("XDG_STATE_HOME", &[".local", "state"])?.join(&folder),
        newer: None,
    })
}

fn absolute_variable(
    env: &dyn Fn(&str) -> Option<OsString>,
    name: &'static str,
) -> Result<PathBuf, PlatformPathsError> {
    let value = env(name)
        .filter(|value| !value.is_empty())
        .ok_or(PlatformPathsError::MissingVariable(name))?;
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(PlatformPathsError::RelativeVariable(name))
    }
}

#[cfg(test)]
mod display_tests {
    use std::path::Path;

    use super::display_path;

    #[test]
    fn verbatim_prefixes_are_hidden_from_people() {
        assert_eq!(display_path(Path::new(r"\\?\C:\Photos")), r"C:\Photos");
        assert_eq!(display_path(Path::new(r"\\?\UNC\nas\raw")), r"\\nas\raw");
        assert_eq!(
            display_path(Path::new(r"\\?\Volume{x}\a")),
            r"\\?\Volume{x}\a"
        );
        assert_eq!(display_path(Path::new("/mnt/e/raw")), "/mnt/e/raw");
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use mochi_core::PathKey;

    use super::{CaseSensitivity, PathKeyError, path_from_key, path_key, roots_overlap};

    #[test]
    fn path_keys_round_trip_and_reject_foreign_encodings() {
        let path = PathBuf::from("photos").join("2026").join("IMG_0001.CR3");
        assert_eq!(path_from_key(&path_key(&path)).unwrap(), path);
        assert_eq!(
            path_from_key(&PathKey::from_bytes(Vec::new())),
            Err(PathKeyError::Empty)
        );
        assert_eq!(
            path_from_key(&PathKey::from_bytes(vec![99, b'a'])),
            Err(PathKeyError::ForeignEncoding { tag: 99 })
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_path_keys_preserve_non_utf8_bytes() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(OsStr::from_bytes(b"/photos/\xff\xfe.nef"));
        let key = path_key(path);
        assert_eq!(key.as_bytes(), b"\x01/photos/\xff\xfe.nef");
        assert_eq!(path_from_key(&key).unwrap(), path);
        assert_ne!(key, path_key(Path::new("/photos/\u{fffd}\u{fffd}.nef")));
        assert_eq!(
            path_from_key(&PathKey::from_bytes(vec![2, b'a', 0])),
            Err(PathKeyError::ForeignEncoding { tag: 2 })
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_keys_preserve_unpaired_surrogates() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let path = PathBuf::from(OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xd800, 0x61]));
        let key = path_key(&path);
        assert_eq!(key.as_bytes()[0], 2);
        assert_eq!(path_from_key(&key).unwrap(), path);
        assert_eq!(
            path_from_key(&PathKey::from_bytes(vec![2, 0x61])),
            Err(PathKeyError::MalformedUtf16)
        );
    }

    #[test]
    fn overlapping_roots_are_detected_component_wise() {
        let root = Path::new("/photos/2026");
        let sensitive = CaseSensitivity::Sensitive;
        assert!(roots_overlap(root, Path::new("/photos/2026"), sensitive));
        assert!(roots_overlap(root, Path::new("/photos"), sensitive));
        assert!(roots_overlap(
            root,
            Path::new("/photos/2026/trip"),
            sensitive
        ));
        assert!(!roots_overlap(
            root,
            Path::new("/photos/2026-trip"),
            sensitive
        ));
        assert!(!roots_overlap(root, Path::new("/photos/2025"), sensitive));
        assert!(!roots_overlap(root, Path::new("/Photos/2026"), sensitive));
        assert!(roots_overlap(
            root,
            Path::new("/PHOTOS/2026/trip"),
            CaseSensitivity::Insensitive
        ));
        assert!(roots_overlap(root, Path::new("/"), sensitive));
    }

    #[cfg(unix)]
    #[test]
    fn xdg_layout_uses_absolute_variables_and_documented_fallbacks() {
        use std::ffi::OsString;

        let env = |name: &str| -> Option<OsString> {
            match name {
                "HOME" => Some("/home/ana".into()),
                "XDG_DATA_HOME" => Some("/data".into()),
                "XDG_CACHE_HOME" => Some("relative/cache".into()),
                "XDG_STATE_HOME" => Some("".into()),
                _ => None,
            }
        };
        let paths = super::xdg_layout(&env, "Mochi").unwrap();
        assert_eq!(paths.data, PathBuf::from("/data/mochi"));
        assert_eq!(paths.cache, PathBuf::from("/home/ana/.cache/mochi"));
        assert_eq!(paths.logs, PathBuf::from("/home/ana/.local/state/mochi"));

        assert_eq!(
            super::xdg_layout(&|_: &str| None, "Mochi"),
            Err(super::PlatformPathsError::MissingVariable("HOME"))
        );
        assert_eq!(
            super::xdg_layout(
                &|name: &str| (name == "HOME").then(|| "home".into()),
                "Mochi"
            ),
            Err(super::PlatformPathsError::RelativeVariable("HOME"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn macos_layout_uses_library_directories() {
        let paths = super::macos_layout(
            &|name: &str| (name == "HOME").then(|| "/Users/ana".into()),
            "Mochi",
        )
        .unwrap();
        assert_eq!(
            paths.data,
            PathBuf::from("/Users/ana/Library/Application Support/Mochi")
        );
        assert_eq!(
            paths.cache,
            PathBuf::from("/Users/ana/Library/Caches/Mochi")
        );
        assert_eq!(paths.logs, PathBuf::from("/Users/ana/Library/Logs/Mochi"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn an_existing_loupe_library_keeps_its_folders_until_mochi_has_data() {
        use std::ffi::OsString;

        let env = |name: &str| -> Option<OsString> { (name == "HOME").then(|| "/home/ana".into()) };
        let with = |existing: &'static [&'static str]| {
            super::NativePlatformPaths::resolve(&env, &|path: &Path| {
                existing
                    .iter()
                    .any(|candidate| path == Path::new(candidate))
            })
            .unwrap()
            .data
        };
        assert_eq!(with(&[]), PathBuf::from("/home/ana/.local/share/mochi"));
        assert_eq!(
            with(&["/home/ana/.local/share/loupe"]),
            PathBuf::from("/home/ana/.local/share/loupe")
        );
        let legacy = super::NativePlatformPaths::resolve(&env, &|path: &Path| {
            path == Path::new("/home/ana/.local/share/loupe")
        })
        .unwrap();
        assert_eq!(
            legacy.newer().map(|newer| newer.data.clone()),
            Some(PathBuf::from("/home/ana/.local/share/mochi"))
        );
        assert_eq!(
            with(&[
                "/home/ana/.local/share/loupe",
                "/home/ana/.local/share/mochi"
            ]),
            PathBuf::from("/home/ana/.local/share/mochi")
        );
    }

    #[cfg(unix)]
    #[test]
    fn renames_every_older_folder_or_none() {
        use super::NativePlatformPaths;

        let root = tempfile::tempdir().unwrap();
        let layout = |name: &str| NativePlatformPaths::for_tests(root.path(), name, None);
        let legacy = NativePlatformPaths {
            newer: Some(Box::new(layout("mochi"))),
            ..layout("loupe")
        };
        std::fs::create_dir_all(legacy.data.join("models")).unwrap();
        std::fs::write(legacy.data.join("library.sqlite"), b"db").unwrap();
        std::fs::create_dir_all(&legacy.cache).unwrap();

        // A non-empty current data folder stops the move and restores the cache.
        std::fs::create_dir_all(&layout("mochi").data).unwrap();
        std::fs::write(layout("mochi").data.join("other"), b"x").unwrap();
        assert!(legacy.rename_to_newer().is_err());
        assert!(legacy.cache.is_dir() && !layout("mochi").cache.exists());
        assert!(legacy.data.join("library.sqlite").is_file());

        std::fs::remove_file(layout("mochi").data.join("other")).unwrap();
        let renamed = legacy.rename_to_newer().unwrap();
        assert_eq!(renamed, layout("mochi"));
        assert_eq!(
            std::fs::read(renamed.data.join("library.sqlite")).unwrap(),
            b"db"
        );
        assert!(renamed.cache.is_dir() && !legacy.cache.exists() && !legacy.data.exists());
        assert!(renamed.newer().is_none());
    }
}

#[cfg(test)]
mod import_tests {
    use mochi_core::PathKey;

    use super::{key_for_this_platform, path_from_key, path_key};

    fn windows(text: &str) -> PathKey {
        let mut bytes = vec![2];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        PathKey::from_bytes(bytes)
    }

    #[test]
    fn keys_from_this_platform_are_unchanged() {
        let key = path_key(std::path::Path::new("photos/2024/a.cr3"));
        assert_eq!(key_for_this_platform(&key, false), Some(key));
        assert_eq!(
            key_for_this_platform(&PathKey::from_bytes(vec![7, 1]), true),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn windows_keys_become_unix_paths() {
        let converted = key_for_this_platform(&windows(r"2024\Trip\ä.cr3"), false).unwrap();
        assert_eq!(
            path_from_key(&converted).unwrap(),
            std::path::PathBuf::from("2024/Trip/ä.cr3")
        );
        // An unpaired surrogate has no UTF-8 spelling.
        let mut odd = vec![2u8];
        odd.extend_from_slice(&0xd800u16.to_le_bytes());
        let odd = PathKey::from_bytes(odd);
        assert_eq!(key_for_this_platform(&odd, false), None);
        assert!(key_for_this_platform(&odd, true).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn unix_keys_become_windows_paths() {
        let unix = |bytes: &[u8]| PathKey::from_bytes([&[1u8][..], bytes].concat());
        let converted = key_for_this_platform(&unix("2024/Trip/ä.cr3".as_bytes()), false).unwrap();
        assert_eq!(
            path_from_key(&converted).unwrap(),
            std::path::PathBuf::from(r"2024\Trip\ä.cr3")
        );
        assert_eq!(key_for_this_platform(&unix(b"\xff.cr3"), false), None);
        assert_eq!(key_for_this_platform(&unix(br"a\b.cr3"), false), None);
        assert!(key_for_this_platform(&unix(b"\xff.cr3"), true).is_some());
    }
}
