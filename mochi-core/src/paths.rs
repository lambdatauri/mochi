//! Platform-neutral path contracts.
//!
//! Native paths never cross into shared crates as display strings. Sources and
//! locations are identified by an opaque [`PathKey`] produced losslessly by
//! `mochi-platform`, and cache files are persisted as a validated
//! [`CacheRelativePath`] that only [`PlatformPaths`] turns into a native path.

use std::fmt;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Lossless native path encoding. Equality is byte equality of the encoding;
/// case folding and canonicalization are the platform adapter's decision.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PathKey(Vec<u8>);

impl PathKey {
    /// Only platform adapters should construct keys from native paths; this
    /// constructor exists for adapters and for keys read back from storage.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Keys cross process boundaries as lowercase hex, because native paths need
/// not be valid Unicode.
impl serde::Serialize for PathKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use std::fmt::Write;
        let mut hex = String::with_capacity(self.0.len() * 2);
        for byte in &self.0 {
            write!(hex, "{byte:02x}").expect("writing to String cannot fail");
        }
        serializer.serialize_str(&hex)
    }
}

impl<'de> serde::Deserialize<'de> for PathKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        let invalid = || serde::de::Error::custom("path key must be non-empty lowercase hex");
        if hex.is_empty() || hex.len() % 2 != 0 {
            return Err(invalid());
        }
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
            .collect::<Option<Vec<u8>>>()
            .map(Self)
            .ok_or_else(invalid)
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum InvalidCacheRelativePath {
    #[error("cache path is empty")]
    Empty,
    #[error("cache path segment {index} is empty")]
    EmptySegment { index: usize },
    #[error("cache path segment {index} is `.` or `..`")]
    DotSegment { index: usize },
    #[error("cache path segment {index} contains a character outside [A-Za-z0-9._-]")]
    InvalidCharacter { index: usize },
    #[error("cache path segment {index} is a reserved Windows device name")]
    ReservedName { index: usize },
    #[error("cache path segment {index} ends with a dot")]
    TrailingDot { index: usize },
}

/// A `/`-separated path under the cache root. Mochi generates every segment,
/// so segments are restricted to a portable character set that means the
/// same thing on every supported filesystem.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CacheRelativePath(String);

impl CacheRelativePath {
    pub fn parse(value: &str) -> Result<Self, InvalidCacheRelativePath> {
        if value.is_empty() {
            return Err(InvalidCacheRelativePath::Empty);
        }
        for (index, segment) in value.split('/').enumerate() {
            validate_segment(index, segment)?;
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Display for CacheRelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn validate_segment(index: usize, segment: &str) -> Result<(), InvalidCacheRelativePath> {
    if segment.is_empty() {
        return Err(InvalidCacheRelativePath::EmptySegment { index });
    }
    if segment == "." || segment == ".." {
        return Err(InvalidCacheRelativePath::DotSegment { index });
    }
    if !segment
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(InvalidCacheRelativePath::InvalidCharacter { index });
    }
    if segment.ends_with('.') {
        return Err(InvalidCacheRelativePath::TrailingDot { index });
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    if is_reserved_windows_name(stem) {
        return Err(InvalidCacheRelativePath::ReservedName { index });
    }
    Ok(())
}

fn is_reserved_windows_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit())
}

/// Per-user application directories resolved by the platform adapter.
pub trait PlatformPaths {
    fn data_dir(&self) -> &Path;
    fn cache_dir(&self) -> &Path;
    fn logs_dir(&self) -> &Path;

    /// Resolve a persisted cache path against the current cache root.
    fn resolve_cache_path(&self, path: &CacheRelativePath) -> PathBuf {
        path.segments()
            .fold(self.cache_dir().to_path_buf(), |resolved, segment| {
                resolved.join(segment)
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{CacheRelativePath, InvalidCacheRelativePath, PathKey, PlatformPaths};

    #[test]
    fn path_keys_round_trip_through_json_as_hex() {
        let key = PathKey::from_bytes(vec![0x00, 0x2f, 0xff, 0x80]);
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(json, "\"002fff80\"");
        assert_eq!(serde_json::from_str::<PathKey>(&json).unwrap(), key);
        for invalid in ["\"\"", "\"abc\"", "\"ABCD\"", "\"zz\"", "12"] {
            assert!(
                serde_json::from_str::<PathKey>(invalid).is_err(),
                "{invalid}"
            );
        }
    }

    struct FixedPaths(PathBuf);

    impl PlatformPaths for FixedPaths {
        fn data_dir(&self) -> &Path {
            &self.0
        }
        fn cache_dir(&self) -> &Path {
            &self.0
        }
        fn logs_dir(&self) -> &Path {
            &self.0
        }
    }

    #[test]
    fn accepts_generated_cache_paths_and_resolves_under_cache_root() {
        let path = CacheRelativePath::parse("previews/ab/abcdef0123.v2.jpg").unwrap();
        let root = std::env::temp_dir().join("mochi-cache");
        assert_eq!(
            FixedPaths(root.clone()).resolve_cache_path(&path),
            root.join("previews").join("ab").join("abcdef0123.v2.jpg")
        );
    }

    #[test]
    fn rejects_paths_that_could_escape_or_differ_across_filesystems() {
        use InvalidCacheRelativePath as E;
        let cases = [
            ("", E::Empty),
            ("/previews", E::EmptySegment { index: 0 }),
            ("previews//a", E::EmptySegment { index: 1 }),
            ("previews/", E::EmptySegment { index: 1 }),
            ("../escape", E::DotSegment { index: 0 }),
            ("a/./b", E::DotSegment { index: 1 }),
            ("C:/previews", E::InvalidCharacter { index: 0 }),
            ("a\\b", E::InvalidCharacter { index: 0 }),
            ("a b", E::InvalidCharacter { index: 0 }),
            ("é", E::InvalidCharacter { index: 0 }),
            ("a/con.jpg", E::ReservedName { index: 1 }),
            ("LPT1", E::ReservedName { index: 0 }),
            ("a.", E::TrailingDot { index: 0 }),
        ];
        for (value, expected) in cases {
            assert_eq!(CacheRelativePath::parse(value), Err(expected), "{value:?}");
        }
        assert!(CacheRelativePath::parse("console.jpg").is_ok());
        assert!(CacheRelativePath::parse("com10").is_ok());
    }
}
