//! Preview cache layout and installation (implementation plan §5.1–5.2).
//!
//! Previews are disposable and content-addressed:
//! `previews/<generator>/<first two hex digits>/<content hash>.webp`, with the
//! thumbnail beside it as `<content hash>.thumb.webp`. Previews made before
//! ADR 0011 end in `.jpg` and are converted beside it to `.from-jpeg.webp`, a
//! name a regeneration never writes, so the two can never overwrite each other. Workers write to unique
//! names under `previews/tmp/`, inside the same cache root, so installation
//! is a rename on one filesystem after the bytes are verified.
#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use loupe_core::preview::EncodedImage;
use loupe_core::{CacheRelativePath, ContentHash, InvalidCacheRelativePath};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const PREVIEWS: &str = "previews";
const TEMPORARY: &str = "tmp";

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("cache I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("the generated file does not match what the worker reported")]
    Mismatch,
    #[error("invalid cache path: {0}")]
    Path(#[from] InvalidCacheRelativePath),
}

/// Temporary outputs for one preview request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TemporaryOutputs {
    pub preview: PathBuf,
    pub thumbnail: PathBuf,
}

/// Final cache locations for one asset and generator version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewPaths {
    pub preview: CacheRelativePath,
    pub thumbnail: CacheRelativePath,
}

/// The preview cache under one root directory.
#[derive(Clone, Debug)]
pub struct PreviewCache {
    root: PathBuf,
}

impl PreviewCache {
    /// `root` is the cache directory from `PlatformPaths`.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Native path of a persisted cache path.
    #[must_use]
    pub fn resolve(&self, path: &CacheRelativePath) -> PathBuf {
        path.segments()
            .fold(self.root.clone(), |resolved, segment| {
                resolved.join(segment)
            })
    }

    pub fn paths(
        &self,
        hash: &ContentHash,
        generator_version: &str,
    ) -> Result<PreviewPaths, CacheError> {
        let digest = hash.digest_hex();
        let name = format!("{digest}-{}", hash.byte_length);
        let base = format!(
            "{PREVIEWS}/{}/{}",
            portable_segment(generator_version),
            &digest[..2]
        );
        Ok(PreviewPaths {
            preview: CacheRelativePath::parse(&format!("{base}/{name}.webp"))?,
            thumbnail: CacheRelativePath::parse(&format!("{base}/{name}.thumb.webp"))?,
        })
    }

    /// Where the WebP conversion of a stored JPEG preview goes. `None` for
    /// a path that is not a JPEG preview.
    #[must_use]
    pub fn converted_path(jpeg: &CacheRelativePath) -> Option<CacheRelativePath> {
        let stem = jpeg.as_str().strip_suffix(".jpg")?;
        CacheRelativePath::parse(&format!("{stem}.from-jpeg.webp")).ok()
    }

    /// Fresh, unused temporary paths. The files themselves are not created.
    pub fn temporary_outputs(&self) -> Result<TemporaryOutputs, CacheError> {
        let directory = self.temporary_directory();
        fs::create_dir_all(&directory)?;
        let stem = Uuid::new_v4().simple().to_string();
        Ok(TemporaryOutputs {
            preview: directory.join(format!("{stem}.webp")),
            thumbnail: directory.join(format!("{stem}.thumb.webp")),
        })
    }

    /// Verify `temporary` against `expected` and move it to `target`. The
    /// previous file at `target` is replaced atomically; it holds the same
    /// content-addressed preview or a stale copy of it.
    pub fn install(
        &self,
        temporary: &Path,
        expected: &EncodedImage,
        target: &CacheRelativePath,
    ) -> Result<(), CacheError> {
        if !temporary.starts_with(self.temporary_directory()) {
            return Err(CacheError::Mismatch);
        }
        let (length, digest) = file_digest(temporary)?;
        if length != expected.byte_length || digest != expected.sha256 {
            let _ = fs::remove_file(temporary);
            return Err(CacheError::Mismatch);
        }
        let destination = self.resolve(target);
        let parent = destination
            .parent()
            .expect("cache paths always have a parent");
        fs::create_dir_all(parent)?;
        fs::rename(temporary, &destination)?;
        sync_directory(parent);
        Ok(())
    }

    /// Whether an installed file still matches its record.
    pub fn verify(&self, path: &CacheRelativePath, expected: &EncodedImage) -> bool {
        file_digest(&self.resolve(path)).is_ok_and(|(length, digest)| {
            length == expected.byte_length && digest == expected.sha256
        })
    }

    /// Remove temporary files left by a crash. Call before workers start.
    pub fn sweep_temporary(&self) -> Result<usize, CacheError> {
        let directory = self.temporary_directory();
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error.into()),
        };
        let mut removed = 0;
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn temporary_directory(&self) -> PathBuf {
        self.root.join(PREVIEWS).join(TEMPORARY)
    }
}

/// Map a version string onto the portable cache-path character set.
fn portable_segment(value: &str) -> String {
    let mapped: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect();
    if mapped.is_empty() {
        "unversioned".to_owned()
    } else {
        mapped
    }
}

fn file_digest(path: &Path) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut length = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        length += read as u64;
        hasher.update(&buffer[..read]);
    }
    let digest = hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            use std::fmt::Write;
            write!(hex, "{byte:02x}").expect("writing to String cannot fail");
            hex
        });
    Ok((length, digest))
}

/// Persist the rename where the platform supports syncing a directory.
fn sync_directory(directory: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(directory) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = directory;
}

#[cfg(test)]
mod tests {
    use std::fs;

    use loupe_core::ContentHash;
    use loupe_core::preview::EncodedImage;

    use super::{CacheError, PreviewCache};

    fn file_digest_of(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn encoded(bytes: &[u8]) -> EncodedImage {
        EncodedImage {
            width: 1,
            height: 1,
            byte_length: bytes.len() as u64,
            sha256: file_digest_of(bytes),
        }
    }

    #[test]
    fn paths_are_content_addressed_and_portable() {
        let cache = PreviewCache::new("/cache".into());
        let hash = ContentHash::blake3([0xab; 32], 12);
        let paths = cache.paths(&hash, "loupe-preview-1+libraw-0.22.2").unwrap();
        let digest = "ab".repeat(32);
        assert_eq!(
            paths.preview.as_str(),
            format!("previews/loupe-preview-1-libraw-0-22-2/ab/{digest}-12.webp")
        );
        assert!(paths.thumbnail.as_str().ends_with("-12.thumb.webp"));
        let old = loupe_core::CacheRelativePath::parse("previews/v/ab/x-12.thumb.jpg").unwrap();
        assert_eq!(
            PreviewCache::converted_path(&old).unwrap().as_str(),
            "previews/v/ab/x-12.thumb.from-jpeg.webp"
        );
        assert!(PreviewCache::converted_path(&paths.preview).is_none());
    }

    #[test]
    fn install_verifies_bytes_before_moving_into_place() {
        let directory = tempfile::tempdir().unwrap();
        let cache = PreviewCache::new(directory.path().to_path_buf());
        let paths = cache.paths(&ContentHash::blake3([1; 32], 3), "v1").unwrap();
        let outputs = cache.temporary_outputs().unwrap();
        fs::write(&outputs.preview, b"jpeg").unwrap();
        cache
            .install(&outputs.preview, &encoded(b"jpeg"), &paths.preview)
            .unwrap();
        assert!(!outputs.preview.exists());
        assert_eq!(fs::read(cache.resolve(&paths.preview)).unwrap(), b"jpeg");
        assert!(cache.verify(&paths.preview, &encoded(b"jpeg")));
        assert!(!cache.verify(&paths.preview, &encoded(b"other")));

        // A file that does not match the worker's report is discarded.
        fs::write(&outputs.thumbnail, b"tampered").unwrap();
        assert!(matches!(
            cache.install(&outputs.thumbnail, &encoded(b"thumb"), &paths.thumbnail),
            Err(CacheError::Mismatch)
        ));
        assert!(!outputs.thumbnail.exists());
        assert!(!cache.resolve(&paths.thumbnail).exists());

        // Only files inside the cache's temporary directory may be installed.
        let outside = directory.path().join("outside.jpg");
        fs::write(&outside, b"jpeg").unwrap();
        assert!(matches!(
            cache.install(&outside, &encoded(b"jpeg"), &paths.thumbnail),
            Err(CacheError::Mismatch)
        ));
        assert!(outside.exists());
    }

    #[test]
    fn sweep_removes_only_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        let cache = PreviewCache::new(directory.path().to_path_buf());
        assert_eq!(cache.sweep_temporary().unwrap(), 0);
        let outputs = cache.temporary_outputs().unwrap();
        fs::write(&outputs.preview, b"partial").unwrap();
        let paths = cache.paths(&ContentHash::blake3([2; 32], 1), "v1").unwrap();
        let kept = cache.temporary_outputs().unwrap();
        fs::write(&kept.preview, b"x").unwrap();
        cache
            .install(&kept.preview, &encoded(b"x"), &paths.preview)
            .unwrap();
        assert_eq!(cache.sweep_temporary().unwrap(), 1);
        assert!(cache.resolve(&paths.preview).exists());
    }
}
