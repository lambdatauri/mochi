//! Platform-independent content identity and contracts.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub mod animals;
pub mod annotations;
pub mod handoff;
mod identity;
mod jobs;
mod paths;
pub mod plugins;
pub mod preview;
mod scan;
pub mod scene;
pub mod sequences;
pub mod theme;
pub mod vision;

pub use identity::{FileIdentity, FileIdentityProvider, FileLocatorFingerprint};
pub use jobs::{JobClaim, JobRepository, JobState};
pub use paths::{CacheRelativePath, InvalidCacheRelativePath, PathKey, PlatformPaths};
pub use scan::{
    EntryClass, EntryClassifier, FileNameMatcher, HashRequest, HashedLocation, LocationRepository,
    MediaKind, PROCESSED_EXTENSIONS, PathCodec, RAW_EXTENSIONS, ScanSummary, StorageMedium,
    is_image_candidate, is_raw_candidate,
};

/// The hash algorithm is part of a durable image identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgorithm {
    Blake3,
}

/// Identity derived from every byte of the original file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ContentHash {
    pub algorithm: HashAlgorithm,
    pub digest: [u8; 32],
    pub byte_length: u64,
}

impl ContentHash {
    #[must_use]
    pub const fn blake3(digest: [u8; 32], byte_length: u64) -> Self {
        Self {
            algorithm: HashAlgorithm::Blake3,
            digest,
            byte_length,
        }
    }

    #[must_use]
    pub fn digest_hex(&self) -> String {
        let mut output = String::with_capacity(64);
        for byte in self.digest {
            use std::fmt::Write;
            write!(&mut output, "{byte:02x}").expect("writing to String cannot fail");
        }
        output
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "blake3:{}:{}",
            self.digest_hex(),
            self.byte_length
        )
    }
}

/// Platform-neutral interface; implementations must hash the complete file.
pub trait ContentHasher {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Progress reports cumulative bytes read. No hash is returned if the file changes.
    fn hash_path(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(u64),
    ) -> Result<ContentHash, Self::Error>;
}

/// Persisted work kinds. The queue stores these names, not Rust enum ordinals.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    SourceReconciliation,
    FullFileHashing,
    MetadataImport,
    PreviewGeneration,
    /// Re-encoding a cached JPEG preview as WebP (ADR 0011).
    PreviewConversion,
    AiAnalysis,
    /// An analysis plugin's model questions (ADR 0025).
    AiPlugin,
    /// A scene-pack image embedding (ADR 0029).
    VisionEmbedding,
    /// The animal pack's detection and naming for one image (ADR 0029).
    AnimalDetection,
    SearchProjection,
    XmpWriteback,
    CacheRelocation,
    ArtifactDownload,
}

impl JobKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceReconciliation => "source_reconciliation",
            Self::FullFileHashing => "full_file_hashing",
            Self::MetadataImport => "metadata_import",
            Self::PreviewGeneration => "preview_generation",
            Self::PreviewConversion => "preview_conversion",
            Self::AiAnalysis => "ai_analysis",
            Self::AiPlugin => "ai_plugin",
            Self::VisionEmbedding => "vision_embedding",
            Self::AnimalDetection => "animal_detection",
            Self::SearchProjection => "search_projection",
            Self::XmpWriteback => "xmp_writeback",
            Self::CacheRelocation => "cache_relocation",
            Self::ArtifactDownload => "artifact_download",
        }
    }

    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        Some(match value {
            "source_reconciliation" => Self::SourceReconciliation,
            "full_file_hashing" => Self::FullFileHashing,
            "metadata_import" => Self::MetadataImport,
            "preview_generation" => Self::PreviewGeneration,
            "preview_conversion" => Self::PreviewConversion,
            "ai_analysis" => Self::AiAnalysis,
            "ai_plugin" => Self::AiPlugin,
            "vision_embedding" => Self::VisionEmbedding,
            "animal_detection" => Self::AnimalDetection,
            "search_projection" => Self::SearchProjection,
            "xmp_writeback" => Self::XmpWriteback,
            "cache_relocation" => Self::CacheRelocation,
            "artifact_download" => Self::ArtifactDownload,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ContentHash, HashAlgorithm, JobKind};

    #[test]
    fn identity_includes_length_and_algorithm() {
        let digest = [7; 32];
        let first = ContentHash::blake3(digest, 10);
        let second = ContentHash::blake3(digest, 11);
        assert_ne!(first, second);
        assert_eq!(first.algorithm, HashAlgorithm::Blake3);
        assert_eq!(first.digest_hex(), "07".repeat(32));
    }

    #[test]
    fn persisted_job_name_round_trips() {
        let kind = JobKind::FullFileHashing;
        assert_eq!(JobKind::from_stored(kind.as_str()), Some(kind));
        assert_eq!(JobKind::from_stored("unknown"), None);
    }
}
