//! Physical file identity for verified-hash reuse (implementation plan §3.2).
//!
//! An identity is emitted only for files on a local filesystem whose file IDs
//! and timestamps are trustworthy, and only when the file lives on the same
//! volume as its source root. Anything uncertain yields no identity, which
//! forces a full hash; a wrong "trusted" answer could attach stale content.

use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use loupe_core::{FileIdentity, FileIdentityProvider, FileLocatorFingerprint};
use sysinfo::Disks;

use crate::paths::{CaseSensitivity, is_within};

/// Leading byte of an encoded identity naming its layout.
#[cfg(unix)]
const UNIX_IDENTITY_TAG: u8 = 1;
#[cfg(windows)]
const WINDOWS_IDENTITY_TAG: u8 = 2;

/// Local filesystems with stable file IDs and fine-grained timestamps. ReFS is
/// excluded until 128-bit file IDs are read; FAT, exFAT, network, and FUSE
/// filesystems are excluded because IDs or timestamps are unreliable there.
const TRUSTED_FILESYSTEMS: &[&str] = &[
    "apfs", "btrfs", "ext2", "ext3", "ext4", "f2fs", "hfs", "ntfs", "xfs", "zfs",
];

#[must_use]
pub fn filesystem_is_trusted(file_system: &str) -> bool {
    TRUSTED_FILESYSTEMS
        .iter()
        .any(|trusted| trusted.eq_ignore_ascii_case(file_system))
}

/// Stable key of the physical volume holding `path`, for per-volume limits.
/// It is not an identity: network shares may report colliding values.
pub fn volume_key(path: &Path) -> io::Result<u64> {
    volume_id(path)
}

/// Fingerprints files beneath one source root.
#[derive(Clone, Debug)]
pub struct NativeFileIdentityProvider {
    /// Volume of the source root when its filesystem is trusted.
    trusted_volume: Option<u64>,
}

impl NativeFileIdentityProvider {
    /// Decide once per scan whether the root's filesystem is trustworthy.
    pub fn for_source_root(root: &Path) -> io::Result<Self> {
        let root = fs::canonicalize(root)?;
        let disks = Disks::new_with_refreshed_list();
        let mounts = disks
            .list()
            .iter()
            .filter_map(|disk| {
                let mount = fs::canonicalize(disk.mount_point()).ok()?;
                Some((mount, disk.file_system().to_string_lossy().into_owned()))
            })
            .collect::<Vec<_>>();
        let Some((mount, file_system)) = containing_mount(&root, &mounts) else {
            return Ok(Self::untrusted());
        };
        if !filesystem_is_trusted(file_system) {
            return Ok(Self::untrusted());
        }
        // Mount tables can omit filesystems (sysinfo hides network mounts on
        // Linux), so a shorter local mount may match a root on another
        // volume. Requiring the same volume closes that gap.
        let root_volume = volume_id(&root)?;
        if root_volume != volume_id(mount)? {
            return Ok(Self::untrusted());
        }
        Ok(Self {
            trusted_volume: Some(root_volume),
        })
    }

    /// A provider that never emits an identity, forcing full hashing.
    #[must_use]
    pub const fn untrusted() -> Self {
        Self {
            trusted_volume: None,
        }
    }

    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        self.trusted_volume.is_some()
    }
}

impl FileIdentityProvider for NativeFileIdentityProvider {
    type Error = io::Error;

    fn fingerprint(&self, path: &Path) -> io::Result<FileLocatorFingerprint> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let identity = match self.trusted_volume {
            Some(volume) => native_identity(path, &metadata, volume)?,
            None => None,
        };
        Ok(FileLocatorFingerprint {
            identity,
            byte_length: metadata.len(),
            modified_at: metadata.modified()?,
        })
    }
}

/// The deepest mount point containing `root`.
pub(crate) fn containing_mount<'a, T>(
    root: &Path,
    mounts: &'a [(PathBuf, T)],
) -> Option<&'a (PathBuf, T)> {
    mounts
        .iter()
        .filter(|(mount, _)| is_within(root, mount, CaseSensitivity::assumed_for_host()))
        .max_by_key(|(mount, _)| mount.components().count())
}

/// Seconds and nanoseconds since the Unix epoch; earlier times are negative.
fn time_token(time: SystemTime) -> [u8; 12] {
    let (seconds, nanos) = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (
            i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
            after.subsec_nanos(),
        ),
        Err(error) => {
            let before = error.duration();
            let seconds = i64::try_from(before.as_secs()).map_or(i64::MIN, |s| -s);
            if before.subsec_nanos() == 0 {
                (seconds, 0)
            } else {
                (seconds - 1, 1_000_000_000 - before.subsec_nanos())
            }
        }
    };
    let mut token = [0_u8; 12];
    token[..8].copy_from_slice(&seconds.to_le_bytes());
    token[8..].copy_from_slice(&nanos.to_le_bytes());
    token
}

#[cfg(unix)]
fn volume_id(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;

    Ok(fs::metadata(path)?.dev())
}

/// Device, inode, and birth time (or inode change time where birth time is
/// unavailable) so a recycled inode never matches an earlier file.
#[cfg(unix)]
fn native_identity(
    _path: &Path,
    metadata: &Metadata,
    trusted_volume: u64,
) -> io::Result<Option<FileIdentity>> {
    use std::os::unix::fs::MetadataExt;

    if metadata.dev() != trusted_volume {
        return Ok(None);
    }
    let token = match metadata.created() {
        Ok(created) => time_token(created),
        Err(_) => {
            let mut token = [0_u8; 12];
            token[..8].copy_from_slice(&metadata.ctime().to_le_bytes());
            let nanos = u32::try_from(metadata.ctime_nsec()).unwrap_or(0);
            token[8..].copy_from_slice(&nanos.to_le_bytes());
            token
        }
    };
    let mut bytes = Vec::with_capacity(29);
    bytes.push(UNIX_IDENTITY_TAG);
    bytes.extend_from_slice(&metadata.dev().to_le_bytes());
    bytes.extend_from_slice(&metadata.ino().to_le_bytes());
    bytes.extend_from_slice(&token);
    Ok(Some(FileIdentity::from_bytes(bytes)))
}

#[cfg(windows)]
fn volume_id(path: &Path) -> io::Result<u64> {
    Ok(windows_information(path)?.volume_serial_number())
}

#[cfg(windows)]
fn windows_information(path: &Path) -> io::Result<winapi_util::file::Information> {
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_FLAG_BACKUP_SEMANTICS lets directories (source roots) be opened.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    winapi_util::file::information(&handle)
}

/// Volume serial, 64-bit file index, and creation time.
#[cfg(windows)]
fn native_identity(
    path: &Path,
    metadata: &Metadata,
    trusted_volume: u64,
) -> io::Result<Option<FileIdentity>> {
    let information = windows_information(path)?;
    if information.volume_serial_number() != trusted_volume {
        return Ok(None);
    }
    let Ok(created) = metadata.created() else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity(29);
    bytes.push(WINDOWS_IDENTITY_TAG);
    bytes.extend_from_slice(&information.volume_serial_number().to_le_bytes());
    bytes.extend_from_slice(&information.file_index().to_le_bytes());
    bytes.extend_from_slice(&time_token(created));
    Ok(Some(FileIdentity::from_bytes(bytes)))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use loupe_core::FileIdentityProvider;

    use super::{NativeFileIdentityProvider, containing_mount, filesystem_is_trusted, time_token};

    #[test]
    fn only_local_filesystems_with_stable_ids_are_trusted() {
        for trusted in ["ext4", "NTFS", "apfs", "xfs", "btrfs"] {
            assert!(filesystem_is_trusted(trusted), "{trusted}");
        }
        for untrusted in [
            "nfs", "nfs4", "cifs", "smb2", "smbfs", "fuseblk", "9p", "drvfs", "vfat", "FAT32",
            "exFAT", "ReFS", "overlay", "tmpfs", "",
        ] {
            assert!(!filesystem_is_trusted(untrusted), "{untrusted}");
        }
    }

    #[test]
    fn deepest_containing_mount_wins() {
        let mounts = vec![
            (PathBuf::from("/"), "ext4".to_owned()),
            (PathBuf::from("/mnt/photos"), "cifs".to_owned()),
            (PathBuf::from("/mnt/photos-archive"), "ext4".to_owned()),
        ];
        let found = containing_mount(&PathBuf::from("/mnt/photos/2026"), &mounts).unwrap();
        assert_eq!(found.1, "cifs");
        let found = containing_mount(&PathBuf::from("/home/ana"), &mounts).unwrap();
        assert_eq!(found.1, "ext4");
        assert!(containing_mount(&PathBuf::from("relative"), &mounts).is_none());
    }

    #[test]
    fn time_tokens_distinguish_instants_on_both_sides_of_the_epoch() {
        let after = UNIX_EPOCH + Duration::new(5, 7);
        // 100 ns is the finest step every platform's `SystemTime` can
        // represent (Windows counts 100 ns ticks).
        let before = UNIX_EPOCH - Duration::new(0, 100);
        assert_ne!(time_token(after), time_token(before));
        assert_eq!(&time_token(before)[..8], &(-1_i64).to_le_bytes());
        assert_eq!(&time_token(before)[8..], &999_999_900_u32.to_le_bytes());
    }

    #[test]
    fn untrusted_provider_reports_size_and_time_without_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.raw");
        fs::write(&path, b"12345").unwrap();
        let fingerprint = NativeFileIdentityProvider::untrusted()
            .fingerprint(&path)
            .unwrap();
        assert_eq!(fingerprint.identity, None);
        assert_eq!(fingerprint.byte_length, 5);
        assert!(
            NativeFileIdentityProvider::untrusted()
                .fingerprint(directory.path())
                .is_err()
        );
    }

    #[test]
    fn trusted_identity_is_shared_by_hard_links_and_differs_between_files() {
        let directory = tempfile::tempdir().unwrap();
        let provider = NativeFileIdentityProvider::for_source_root(directory.path()).unwrap();
        if !provider.is_trusted() {
            // The temporary directory's filesystem is not trusted on this host
            // (for example 9p under WSL); identity behavior is not observable.
            return;
        }
        let first = directory.path().join("a.raw");
        let link = directory.path().join("b.raw");
        let other = directory.path().join("c.raw");
        fs::write(&first, b"same").unwrap();
        fs::write(&other, b"same").unwrap();
        fs::hard_link(&first, &link).unwrap();

        let first_identity = provider.fingerprint(&first).unwrap().identity.unwrap();
        assert_eq!(
            provider.fingerprint(&link).unwrap().identity.unwrap(),
            first_identity
        );
        assert_ne!(
            provider.fingerprint(&other).unwrap().identity.unwrap(),
            first_identity
        );
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_fingerprinted() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("a.raw");
        let link = directory.path().join("link.raw");
        fs::write(&target, b"x").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(
            NativeFileIdentityProvider::untrusted()
                .fingerprint(&link)
                .is_err()
        );
    }
}
