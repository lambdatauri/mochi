//! Native path encoding, source-root comparison, and per-user directories.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use loupe_core::{PathCodec, PathKey, PlatformPaths};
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
}

impl NativePlatformPaths {
    pub fn from_environment() -> Result<Self, PlatformPathsError> {
        Self::resolve(&|name| std::env::var_os(name))
    }

    #[cfg(windows)]
    fn resolve(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, PlatformPathsError> {
        let local = absolute_variable(env, "LOCALAPPDATA")?.join("Loupe");
        Ok(Self {
            data: local.join("Data"),
            cache: local.join("Cache"),
            logs: local.join("Logs"),
        })
    }

    #[cfg(target_os = "macos")]
    fn resolve(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, PlatformPathsError> {
        macos_layout(env)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn resolve(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, PlatformPathsError> {
        xdg_layout(env)
    }

    #[cfg(not(any(windows, unix)))]
    fn resolve(_env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, PlatformPathsError> {
        Err(PlatformPathsError::UnsupportedOs)
    }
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
) -> Result<NativePlatformPaths, PlatformPathsError> {
    let library = absolute_variable(env, "HOME")?.join("Library");
    Ok(NativePlatformPaths {
        data: library.join("Application Support").join("Loupe"),
        cache: library.join("Caches").join("Loupe"),
        logs: library.join("Logs").join("Loupe"),
    })
}

/// XDG base directories. Unset, empty, or relative values fall back to the
/// specification's `$HOME` defaults.
#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
fn xdg_layout(
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<NativePlatformPaths, PlatformPathsError> {
    let base = |variable: &'static str, fallback: &[&str]| match env(variable).map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(path),
        _ => Ok(fallback
            .iter()
            .fold(absolute_variable(env, "HOME")?, |path, part| {
                path.join(part)
            })),
    };
    Ok(NativePlatformPaths {
        data: base("XDG_DATA_HOME", &[".local", "share"])?.join("loupe"),
        cache: base("XDG_CACHE_HOME", &[".cache"])?.join("loupe"),
        logs: base("XDG_STATE_HOME", &[".local", "state"])?.join("loupe"),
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

    use loupe_core::PathKey;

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
        let paths = super::xdg_layout(&env).unwrap();
        assert_eq!(paths.data, PathBuf::from("/data/loupe"));
        assert_eq!(paths.cache, PathBuf::from("/home/ana/.cache/loupe"));
        assert_eq!(paths.logs, PathBuf::from("/home/ana/.local/state/loupe"));

        assert_eq!(
            super::xdg_layout(&|_: &str| None),
            Err(super::PlatformPathsError::MissingVariable("HOME"))
        );
        assert_eq!(
            super::xdg_layout(&|name: &str| (name == "HOME").then(|| "home".into())),
            Err(super::PlatformPathsError::RelativeVariable("HOME"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn macos_layout_uses_library_directories() {
        let paths =
            super::macos_layout(&|name: &str| (name == "HOME").then(|| "/Users/ana".into()))
                .unwrap();
        assert_eq!(
            paths.data,
            PathBuf::from("/Users/ana/Library/Application Support/Loupe")
        );
        assert_eq!(
            paths.cache,
            PathBuf::from("/Users/ana/Library/Caches/Loupe")
        );
        assert_eq!(paths.logs, PathBuf::from("/Users/ana/Library/Logs/Loupe"));
    }
}
