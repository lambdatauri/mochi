//! Contracts between source discovery, platform adapters, and persistence.

use std::ffi::OsStr;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::{ContentHash, FileLocatorFingerprint, PathKey};

/// LibRaw-compatible proprietary RAW and DNG extensions indexed by the MVP.
/// Candidates are validated by the preview worker; the extension only selects them.
pub const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "ari", "arw", "bay", "cr2", "cr3", "crw", "dcr", "dcs", "dng", "erf", "fff", "gpr",
    "iiq", "k25", "kdc", "mef", "mos", "mrw", "nef", "nrw", "orf", "ori", "pef", "raf", "raw",
    "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];

/// Whether a file name has a RAW or DNG extension, ignoring ASCII case.
/// macOS AppleDouble files (`._IMG_1.CR2`), which hold Finder metadata for
/// the file of the same name on non-Apple volumes, are never candidates.
#[must_use]
pub fn is_raw_candidate(file_name: &OsStr) -> bool {
    if file_name.as_encoded_bytes().starts_with(b"._") {
        return false;
    }
    Path::new(file_name)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            RAW_EXTENSIONS
                .iter()
                .any(|raw| raw.eq_ignore_ascii_case(extension))
        })
}

/// How the scanner must treat a directory entry, decided from metadata that
/// was read without following links or recalling cloud content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryClass {
    File,
    Directory,
    /// Symbolic link, junction, or other name-surrogate reparse point; never followed.
    Link,
    /// Cloud-sync placeholder whose content is not local; reading it would download it.
    CloudPlaceholder,
    /// Devices, sockets, pipes, and anything else that is not indexed.
    Other,
}

pub trait EntryClassifier {
    /// `metadata` must come from `symlink_metadata` or a directory listing.
    fn classify(&self, metadata: &Metadata) -> EntryClass;
}

/// Directory-aware filename comparison supplied by the platform adapter.
/// Case behavior may differ between volumes or even directories.
pub trait FileNameMatcher {
    fn equivalent(&self, directory: &Path, left: &OsStr, right: &OsStr) -> bool;
}

/// Lossless conversion between native paths and persisted [`PathKey`]s.
pub trait PathCodec {
    type Error: std::error::Error + Send + Sync + 'static;

    fn encode(&self, path: &Path) -> PathKey;
    fn decode(&self, key: &PathKey) -> Result<PathBuf, Self::Error>;
}

/// A fully hashed location ready to attach to its logical asset.
#[derive(Clone, Debug)]
pub struct HashedLocation<'a> {
    pub source_id: Uuid,
    pub relative_path: &'a PathKey,
    pub display_path: &'a str,
    pub hash: ContentHash,
    /// Fingerprint captured before hashing and confirmed unchanged afterwards.
    pub fingerprint: &'a FileLocatorFingerprint,
    /// Scan generation that observed this location.
    pub generation: u64,
}

/// Whether a volume's storage slows down when reads interleave, which decides
/// how many files are hashed from it at once.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum StorageMedium {
    /// Solid-state storage serves several streams without seeking.
    SolidState,
    /// Spinning disks seek between interleaved streams.
    Rotational,
    /// The platform did not report the medium; treated as rotational.
    #[default]
    Unknown,
}

/// Persisted request to fully hash one location.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HashRequest {
    pub source_id: Uuid,
    pub relative_path: PathKey,
    pub display_path: String,
    pub generation: u64,
    /// Size found by the scan, for progress estimates; `None` for requests
    /// queued before sizes were recorded.
    pub byte_length: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanSummary {
    /// Locations newly marked missing by this scan.
    pub missing_locations: u64,
    /// Assets left without any retained location.
    pub orphaned_assets: u64,
}

/// Persistence needed by source reconciliation. Every method is one durable
/// transaction, so an interrupted scan leaves consistent state behind.
pub trait LocationRepository {
    type Error: std::error::Error + Send + Sync + 'static;

    fn begin_source_scan(&mut self, source_id: Uuid) -> Result<u64, Self::Error>;
    fn reusable_hash(
        &self,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, Self::Error>;
    /// The hash recorded for the retained location at `relative_path` in
    /// `source_id`, when its recorded size and modification time match
    /// `fingerprint`. Only for fingerprints that allow reuse by path.
    fn reusable_hash_at_path(
        &self,
        source_id: Uuid,
        relative_path: &PathKey,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, Self::Error>;
    fn register_hashed_location(
        &mut self,
        location: &HashedLocation<'_>,
    ) -> Result<Uuid, Self::Error>;
    /// Stamp a known location as seen while its hash is pending.
    fn touch_location(
        &mut self,
        source_id: Uuid,
        relative_path: &PathKey,
        generation: u64,
    ) -> Result<bool, Self::Error>;
    /// Persist a hashing job; repeating the same request is idempotent.
    fn enqueue_hash(&mut self, request: &HashRequest, now: i64) -> Result<Uuid, Self::Error>;
    fn finish_source_scan(
        &mut self,
        source_id: Uuid,
        generation: u64,
    ) -> Result<ScanSummary, Self::Error>;
    fn mark_source_offline(&mut self, source_id: Uuid) -> Result<(), Self::Error>;
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::is_raw_candidate;

    #[test]
    fn raw_candidates_are_selected_by_extension_ignoring_case() {
        for name in [
            "IMG_0001.CR3",
            "a.nef",
            "b.DnG",
            "archive.tar.arw",
            ".hidden.arw",
            "_DSC1.ARW",
        ] {
            assert!(is_raw_candidate(OsStr::new(name)), "{name}");
        }
        for name in [
            "a.jpg",
            "a.xmp",
            "a.cr3.xmp",
            "cr3",
            ".cr3",
            "a.",
            "a.tif",
            "._DSC04991.ARW",
            "._a.cr3",
        ] {
            assert!(!is_raw_candidate(OsStr::new(name)), "{name}");
        }
    }
}
