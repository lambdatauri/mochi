# ADR 0002: Path keys and trusted file identity

Status: accepted for implementation. Windows behavior is compile-checked only and still needs native tests.

**Path keys.** A `PathKey` has a 1-byte encoding tag followed by the native path. Tag 1 means raw Unix bytes, and tag 2 means Windows UTF-16LE code units. Both round-trip without loss, including non-UTF-8 bytes and unpaired surrogates. If a database is opened on a platform whose tag doesn't match, decoding fails instead of resolving the wrong path. Rust's `OsStr::as_encoded_bytes` is not used because its encoding is unspecified and must not be persisted.

**Overlap.** Source roots are compared component by component after canonicalization. On Windows and macOS the comparison is case-insensitive. That can only reject more overlaps, so a file is never counted twice. Bind mounts on Linux are not detected. A file reached through one is reported as a duplicate copy, not merged.

**Trusted identity.** A fingerprint carries an identity only when all of these hold:

- The source root's containing mount uses NTFS (including Linux `ntfs3`), APFS, HFS, ext2–4, XFS, Btrfs, F2FS or ZFS.
- The root is on the same volume as that mount point.
- The file is on the root's volume.

Everything else gets no identity. Network, FUSE, WSL drvfs/9p and ReFS are fully rehashed; local FAT/exFAT and `fuseblk` disks reuse hashes by path instead (ADR 0031). ReFS is excluded until 128-bit file IDs are read. The volume check is required because `sysinfo` leaves CIFS/NFS mounts out of its Linux mount list, so a network root would otherwise match `/`.

**Identity contents.**

- Unix: volume, inode, and birth time, falling back to inode change time. The volume is the filesystem UUID where Linux exposes one, else the device number (ADR 0031).
- Windows: volume serial, 64-bit file index, and creation time.

The time token keeps a recycled file ID from matching an earlier file. Windows identity is read with `winapi-util`, so `mochi-platform` keeps `forbid(unsafe_code)`. The hash cache is keyed by identity and is valid only while size and modification time (integer nanoseconds) still match.

**Reconciliation.**

- Each full scan increments the source's generation.
- A location is stamped when it is registered, or touched if its hash is still pending.
- Finishing the scan marks unstamped locations `missing`. It is refused if a newer scan has started.
- An unavailable source marks its locations `offline` and never `missing`.
- Statistics count only retained (non-missing) locations.
- An asset with no retained location is orphaned until a matching location reappears.

Migration 0001 was changed before release: `modified_at TEXT` became `modified_ns INTEGER`, and `file_identity` was added.

**Scanning.** The walker visits each directory's RAW/DNG candidates in name order before descending into its subdirectories. It never follows links or junctions below the source root. Unreadable directories, unreadable entries, and cloud placeholder directories leave the scan incomplete, and an incomplete scan never marks anything missing. A placeholder RAW file is not read, but a known location for it is stamped as seen so it stays retained. Hashing jobs are keyed by scan generation, so untrusted sources are fully rehashed on every scan. A late job from an older scan cannot lower a location's `last_seen_generation`. The hash limiter defaults to two streams globally and one per volume. The indexer depends only on `mochi-core` contracts (`LocationRepository`, `PathCodec`, `EntryClassifier`, `FileIdentityProvider`). Placeholder detection uses Windows `OFFLINE`/`RECALL_ON_OPEN`/`RECALL_ON_DATA_ACCESS` attributes and the macOS `SF_DATALESS` flag, and has not been tested natively on either platform yet.
