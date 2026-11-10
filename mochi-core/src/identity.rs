//! Physical file fingerprints used to decide whether a verified hash may be reused.

use std::path::Path;
use std::time::SystemTime;

/// Opaque platform identity covering the volume, the file ID, and a creation
/// or change token that distinguishes a recycled file ID. Adapters produce one
/// only when the filesystem's identity and timestamps are trustworthy.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FileIdentity(Vec<u8>);

impl FileIdentity {
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Observed state of one physical location before hashing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileLocatorFingerprint {
    /// `None` when identity or timestamp fidelity is uncertain; the file must
    /// then be fully hashed.
    pub identity: Option<FileIdentity>,
    pub byte_length: u64,
    pub modified_at: SystemTime,
    /// True when, without an identity, a hash already verified at the same
    /// source and relative path may be reused while size and modification
    /// time still match. Only local disks whose file IDs are unreliable
    /// (FAT, exFAT, NTFS through FUSE) allow it; network and FUSE mounts
    /// never do (ADR 0031).
    pub reuse_by_path: bool,
}

pub trait FileIdentityProvider {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Fingerprint a regular file without following a final symbolic link.
    fn fingerprint(&self, path: &Path) -> Result<FileLocatorFingerprint, Self::Error>;
}
