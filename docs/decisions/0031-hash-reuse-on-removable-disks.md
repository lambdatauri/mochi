# ADR 0031: Reuse hashes on removable disks

Status: accepted.

## Context

The owner asked why re-attaching a folder took so long. Relocating itself is cheap: it checks 20 sampled files and changes one row (ADR 0015). The rescan that follows hashed every file again. The owner's photo drives are exFAT and NTFS, and none of them got a file identity, so no hash could be reused:

- exFAT and FAT are excluded from trusted identity (ADR 0002) because they have no stable file IDs.
- On Linux the kernel NTFS driver reports `ntfs3`, but the trusted list only named `ntfs`.
- Even on a trusted filesystem, the Unix identity included `st_dev`. A USB disk attached again often gets another device number, which invalidated every cached hash.

This happened on every scan of these drives, not only after a relocation: a disk plugged back in at the same path was also fully rehashed.

## Decision

- **`ntfs3` is trusted.** Its inode numbers are MFT record numbers and its timestamps are fine-grained. `fuseblk` (ntfs-3g) stays untrusted, because FUSE file IDs and timestamps are not guaranteed.
- **Unix identities name the stable volume.** When Linux exposes a filesystem UUID through `/dev/disk/by-uuid`, the identity uses tag 3: the length-prefixed volume identity (`uuid:…`), then the inode and the time token. Without a UUID (macOS, or devices without a by-uuid link), tag 1 with the device number stays. `st_dev` is still used to check that each file is on the root's volume. Windows already used the volume serial and is unchanged.
- **Local disks without trustworthy file IDs reuse hashes by path.** A source whose root is on a local block-device mount with an untrusted filesystem (FAT, exFAT, `fuseblk`) produces fingerprints with `reuse_by_path`. The fingerprint carries no identity, and the file must be on the root's volume. The scan then reuses the hash of the location already recorded at the same source and relative path, but only when that location:
  - is not missing,
  - has the same byte length,
  - has the same modification time in integer nanoseconds.

  Relocated folders keep their locations, because locations are stored relative to the root. A rescan after Re-attach or Locate therefore reuses every unchanged file.
- Network and FUSE sources, and roots whose volume cannot be determined, still hash every file on every scan. Plan §3.2 and §3.3 were updated.

## Consequences

- Rescanning, re-attaching, or plugging an exFAT/FAT disk back in only hashes files whose size or modification time changed.
- Path reuse is weaker than identity reuse. A file replaced by different content with the same size and the same modification time to the nanosecond (the filesystem's resolution is 10 ms on exFAT and 2 s on FAT) at the same path would keep its old hash. This takes a deliberate timestamp copy, and the owner accepted the risk. A FAT timestamp shifted by a time-zone change only causes a rehash.
- On Linux, every identity cached before this change was written with tag 1 and the device number. Sources on trusted filesystems are therefore fully hashed once more on their first scan after upgrading. Content identity is unchanged, so no analysis or edit is lost.
- Two disks cloned block for block share a UUID, inode numbers and birth times. Once their files diverge, the size or modification time still differs, unless timestamps were copied on purpose.
- Verified on the owner's machine: exFAT roots reuse by path, the `ntfs3` root is trusted, and ext4 and `ntfs3` identities carry the `uuid:` volume. Windows behaviour is compile-checked only.
