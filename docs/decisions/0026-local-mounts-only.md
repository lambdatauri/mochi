# ADR 0026: List only local disks when probing volumes

Status: accepted.

## Context

On the owner's Linux machine, Mochi froze at startup right after logging `Mochi starting`, with a blank window. The app test suites hung the same way. One runtime thread was blocked in the kernel waiting on a FUSE reply. The Keybase redirector mount at `/keybase` had stopped answering, and even `stat -f /keybase` never returned.

Volume identity (ADR 0015), storage medium (ADR 0016), trusted-filesystem checks, and free-space preflight all listed disks through `sysinfo::Disks::new_with_refreshed_list()`. On Linux that calls `statvfs` on every mount except a few pseudo filesystems, NFS, and CIFS. FUSE mounts are not skipped, so one unrelated hung mount blocked the source availability check that startup waits for.

## Decision

- On Linux, `mochi-platform` reads `/proc/self/mounts` itself and keeps only mounts whose source is a `/dev/` block device. It drops `fuse` and `fuse.*` filesystems, even when they name `/dev/fuse`, and also snap images and optical media. `fuseblk` (for example NTFS through ntfs-3g) is a real disk and is kept.
- A mount point is canonicalized only after it is known to be a local disk. The medium comes from the disk's `queue/rotational` in `/sys`, not from a filesystem call.
- Free space comes from one `statvfs` on the requested path, through the safe `rustix` binding, never from listing every disk. Windows and macOS keep `sysinfo`.

## Consequences

- Network and FUSE folders still work as sources. They get no volume identity, medium, or trusted identity, which matches how ADR 0015 and ADR 0016 already treated network mounts.
- A source that lives on a hung mount can still block the calls that read that source. Unrelated mounts no longer can.
