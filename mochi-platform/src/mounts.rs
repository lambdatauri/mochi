//! Mounted local disks, listed without touching any other filesystem.
//!
//! A hung FUSE or network mount (a stalled Keybase or sshfs mount, a `hard`
//! NFS share) blocks every call that reaches it, including `statvfs` and
//! `canonicalize`. On Linux the mount table is read from `/proc` and only
//! mounts backed by a block device are kept; the medium comes from `/sys`.
//! Nothing is asked of a mount before it is known to be a local disk.

use std::fs;
use std::path::{Path, PathBuf};

use mochi_core::StorageMedium;

/// A mounted volume backed by a local block device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LocalMount {
    /// Canonical mount point.
    pub mount_point: PathBuf,
    /// The device as the mount table names it, e.g. `/dev/sdb2`.
    pub device: PathBuf,
    pub file_system: String,
    pub medium: StorageMedium,
}

/// Every mounted local disk.
#[cfg(target_os = "linux")]
pub(crate) fn local_mounts() -> Vec<LocalMount> {
    let Ok(table) = fs::read_to_string("/proc/self/mounts") else {
        return Vec::new();
    };
    parse_mounts(&table)
        .into_iter()
        .filter_map(|(device, mount_point, file_system)| {
            let mount_point = fs::canonicalize(&mount_point).ok()?;
            let medium = medium_of_device(&device);
            Some(LocalMount {
                mount_point,
                device,
                file_system,
                medium,
            })
        })
        .collect()
}

/// Elsewhere the platform's own disk list has no such hazard.
#[cfg(not(target_os = "linux"))]
pub(crate) fn local_mounts() -> Vec<LocalMount> {
    use sysinfo::{DiskKind, Disks};

    let disks = Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter_map(|disk| {
            Some(LocalMount {
                mount_point: fs::canonicalize(disk.mount_point()).ok()?,
                device: PathBuf::from(disk.name()),
                file_system: disk.file_system().to_string_lossy().into_owned(),
                medium: match disk.kind() {
                    DiskKind::SSD => StorageMedium::SolidState,
                    DiskKind::HDD => StorageMedium::Rotational,
                    DiskKind::Unknown(_) => StorageMedium::Unknown,
                },
            })
        })
        .collect()
}

/// `(device, mount point, filesystem)` for mounts backed by a block device,
/// from `/proc/self/mounts` text. Pseudo, network, and FUSE mounts (Keybase,
/// sshfs, gvfs, the document portal) are left out, as are snap images and
/// optical media.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_mounts(table: &str) -> Vec<(PathBuf, PathBuf, String)> {
    table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let device = unescape(fields.next()?);
            let mount_point = unescape(fields.next()?);
            let file_system = fields.next()?.to_owned();
            // `fuseblk` is a real disk (NTFS through ntfs-3g); other FUSE
            // mounts may name `/dev/fuse` as their device.
            let fuse = file_system == "fuse" || file_system.starts_with("fuse.");
            let local = device.starts_with("/dev/")
                && !fuse
                && !matches!(file_system.as_str(), "squashfs" | "iso9660");
            local.then(|| {
                (
                    PathBuf::from(device),
                    PathBuf::from(mount_point),
                    file_system,
                )
            })
        })
        .collect()
}

/// The mount table escapes space, tab, newline, and backslash as octal.
fn unescape(field: &str) -> String {
    field
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// `queue/rotational` of the device's disk. A partition's sysfs directory
/// sits inside its disk's, which holds the queue.
#[cfg(target_os = "linux")]
fn medium_of_device(device: &Path) -> StorageMedium {
    let Ok(device) = fs::canonicalize(device) else {
        return StorageMedium::Unknown;
    };
    let Some(name) = device.file_name() else {
        return StorageMedium::Unknown;
    };
    let Ok(node) = fs::canonicalize(Path::new("/sys/class/block").join(name)) else {
        return StorageMedium::Unknown;
    };
    [Some(node.as_path()), node.parent()]
        .into_iter()
        .flatten()
        .find_map(|directory| fs::read_to_string(directory.join("queue/rotational")).ok())
        .map_or(StorageMedium::Unknown, |value| match value.trim() {
            "0" => StorageMedium::SolidState,
            "1" => StorageMedium::Rotational,
            _ => StorageMedium::Unknown,
        })
}

/// Free bytes on the filesystem holding `path`, asked of that filesystem
/// alone.
#[cfg(unix)]
pub(crate) fn available_space(path: &Path) -> Option<u64> {
    let stats = rustix::fs::statvfs(path).ok()?;
    stats.f_bavail.checked_mul(stats.f_frsize)
}

#[cfg(not(unix))]
pub(crate) fn available_space(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|disk| path.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(sysinfo::Disk::available_space)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{available_space, local_mounts, parse_mounts};

    #[test]
    fn only_block_device_mounts_are_listed() {
        let table = "\
/dev/nvme1n1p2 / ext4 rw,noatime 0 0
proc /proc proc rw 0 0
keybase-redirector /keybase fuse rw,nosuid,nodev,user_id=0 0 0
/dev/fuse /run/user/1000/keybase/kbfs fuse rw 0 0
gvfsd-fuse /run/user/1000/gvfs fuse.gvfsd-fuse rw 0 0
portal /run/user/1000/doc fuse.portal rw 0 0
server:/export /mnt/nas nfs4 rw,hard 0 0
/dev/sdb2 /run/media/jose/PHOTOS ext4 rw 0 0
/dev/sdd2 /run/media/jose/Union\\040SSD ntfs3 rw 0 0
/dev/sde1 /run/media/jose/Old fuseblk rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
";
        let mounts = parse_mounts(table);
        let points: Vec<PathBuf> = mounts.iter().map(|(_, point, _)| point.clone()).collect();
        assert_eq!(
            points,
            [
                PathBuf::from("/"),
                PathBuf::from("/run/media/jose/PHOTOS"),
                PathBuf::from("/run/media/jose/Union SSD"),
                PathBuf::from("/run/media/jose/Old"),
            ]
        );
        assert_eq!(mounts[2].2, "ntfs3");
    }

    #[test]
    fn the_host_lists_its_root_and_free_space() {
        let directory = tempfile::tempdir().unwrap();
        assert!(available_space(directory.path()).is_some_and(|free| free > 0));
        // Containers may mount the root from an overlay with no device.
        for mount in local_mounts() {
            assert!(mount.mount_point.is_absolute());
        }
    }
}
