//! Volume identity for recognizing a disk after its drive letter or mount
//! point changes (implementation plan §3.2, ADR 0015).
//!
//! An identity is emitted only where the platform exposes a value that
//! survives remounting: the volume serial on Windows and the filesystem UUID
//! on Linux. Elsewhere, and for volumes whose identity cannot be read, the
//! result is `None` and a moved folder can only be located by hand.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mochi_core::StorageMedium;
use sysinfo::{DiskKind, Disks};

use crate::file_identity::{containing_mount, volume_key};
use crate::paths::{CaseSensitivity, is_within};

/// A mounted volume.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolumeIdentity {
    /// Stable identity such as `serial:1a2b3c4d` or `uuid:…`.
    pub id: String,
    pub label: Option<String>,
    /// Canonical mount point, e.g. `\\?\F:\` or `/media/photos`.
    pub mount_point: PathBuf,
}

/// Every mounted volume whose identity can be read.
#[must_use]
pub fn mounted_volumes() -> Vec<VolumeIdentity> {
    let disks = Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter_map(|disk| {
            let mount_point = fs::canonicalize(disk.mount_point()).ok()?;
            let id = volume_identity(&mount_point, Path::new(disk.name()))?;
            let label = Some(disk.name().to_string_lossy().trim().to_owned())
                .filter(|name| !name.is_empty() && !name.starts_with('/'));
            Some(VolumeIdentity {
                id,
                label,
                mount_point,
            })
        })
        .collect()
}

/// The volume holding `path` and the path relative to its mount point, or
/// `None` when the volume's identity cannot be read.
pub fn volume_of(path: &Path) -> io::Result<Option<(VolumeIdentity, PathBuf)>> {
    let path = fs::canonicalize(path)?;
    let volumes = mounted_volumes();
    Ok(containing_volume(&path, &volumes)
        .map(|volume| (volume.clone(), relative_to(&path, &volume.mount_point))))
}

/// Storage medium of the volume holding `path`, as the platform reports it:
/// the seek-penalty property on Windows and `queue/rotational` on Linux.
/// Network shares, WSL drive mounts, and USB bridges that do not answer the
/// query report `Unknown`.
pub fn storage_medium(path: &Path) -> io::Result<StorageMedium> {
    let path = fs::canonicalize(path)?;
    let disks = Disks::new_with_refreshed_list();
    let mounts = disks
        .list()
        .iter()
        .filter_map(|disk| Some((fs::canonicalize(disk.mount_point()).ok()?, disk.kind())))
        .collect::<Vec<_>>();
    let Some((mount, kind)) = containing_mount(&path, &mounts) else {
        return Ok(StorageMedium::Unknown);
    };
    // Mount tables can omit filesystems (sysinfo hides network mounts on
    // Linux), so a shorter local mount may match a path on another volume.
    if volume_key(&path)? != volume_key(mount)? {
        return Ok(StorageMedium::Unknown);
    }
    Ok(medium_of(*kind))
}

fn medium_of(kind: DiskKind) -> StorageMedium {
    match kind {
        DiskKind::SSD => StorageMedium::SolidState,
        DiskKind::HDD => StorageMedium::Rotational,
        DiskKind::Unknown(_) => StorageMedium::Unknown,
    }
}

/// The deepest volume whose mount point contains `path`.
fn containing_volume<'a>(path: &Path, volumes: &'a [VolumeIdentity]) -> Option<&'a VolumeIdentity> {
    volumes
        .iter()
        .filter(|volume| {
            is_within(
                path,
                &volume.mount_point,
                CaseSensitivity::assumed_for_host(),
            )
        })
        .max_by_key(|volume| volume.mount_point.components().count())
}

/// `path` without the leading components of `ancestor`, which must contain
/// it. Compared by component count so case differences cannot break it.
fn relative_to(path: &Path, ancestor: &Path) -> PathBuf {
    path.components()
        .skip(ancestor.components().count())
        .collect()
}

/// Windows: the volume serial read from a handle to the mount point. It
/// changes only when the volume is formatted.
#[cfg(windows)]
fn volume_identity(mount_point: &Path, _device: &Path) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_FLAG_BACKUP_SEMANTICS lets a directory be opened.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(mount_point)
        .ok()?;
    let information = winapi_util::file::information(&handle).ok()?;
    Some(format!("serial:{:08x}", information.volume_serial_number()))
}

/// Linux: the filesystem UUID whose `/dev/disk/by-uuid` link names the
/// volume's device.
#[cfg(target_os = "linux")]
fn volume_identity(_mount_point: &Path, device: &Path) -> Option<String> {
    let device = fs::canonicalize(device).ok()?;
    fs::read_dir("/dev/disk/by-uuid")
        .ok()?
        .filter_map(Result::ok)
        .find(|entry| fs::canonicalize(entry.path()).is_ok_and(|target| target == device))
        .map(|entry| format!("uuid:{}", entry.file_name().to_string_lossy()))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn volume_identity(_mount_point: &Path, _device: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use mochi_core::StorageMedium;
    use sysinfo::DiskKind;

    use super::{
        VolumeIdentity, containing_volume, medium_of, relative_to, storage_medium, volume_of,
    };

    fn volume(id: &str, mount: &str) -> VolumeIdentity {
        VolumeIdentity {
            id: id.to_owned(),
            label: None,
            mount_point: PathBuf::from(mount),
        }
    }

    #[test]
    fn relative_path_drops_the_mount_point() {
        assert_eq!(
            relative_to(
                Path::new("/media/disk/photos/2024"),
                Path::new("/media/disk")
            ),
            PathBuf::from("photos/2024")
        );
        assert_eq!(
            relative_to(Path::new("/media/disk"), Path::new("/media/disk")),
            PathBuf::new()
        );
    }

    #[test]
    fn deepest_mount_holds_the_path() {
        let volumes = [volume("uuid:root", "/"), volume("uuid:disk", "/media/disk")];
        let found = containing_volume(Path::new("/media/disk/photos"), &volumes).unwrap();
        assert_eq!(found.id, "uuid:disk");
        let found = containing_volume(Path::new("/home/photos"), &volumes).unwrap();
        assert_eq!(found.id, "uuid:root");
    }

    #[test]
    fn host_volume_lookup_is_consistent() {
        let directory = tempfile::tempdir().unwrap();
        // Hosts without readable identities (containers, WSL) report none.
        if let Some((volume, relative)) = volume_of(directory.path()).unwrap() {
            assert!(!volume.id.is_empty());
            assert_eq!(
                std::fs::canonicalize(volume.mount_point.join(relative)).unwrap(),
                std::fs::canonicalize(directory.path()).unwrap()
            );
        }
    }

    #[test]
    fn missing_path_is_an_error() {
        assert!(volume_of(Path::new("/definitely/not/here/mochi")).is_err());
    }

    #[test]
    fn disk_kinds_map_to_media() {
        assert_eq!(medium_of(DiskKind::SSD), StorageMedium::SolidState);
        assert_eq!(medium_of(DiskKind::HDD), StorageMedium::Rotational);
        assert_eq!(medium_of(DiskKind::Unknown(-1)), StorageMedium::Unknown);
    }

    #[test]
    fn host_medium_lookup_succeeds_for_existing_paths() {
        let directory = tempfile::tempdir().unwrap();
        // Any medium is valid; containers and WSL typically report unknown.
        storage_medium(directory.path()).unwrap();
        assert!(storage_medium(Path::new("/definitely/not/here/mochi")).is_err());
    }
}
