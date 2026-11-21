# ADR 0036: Import a library and rescan quickly

Status: accepted for implementation (owner request, 2026-11-21). Built and tested on Linux with generated libraries. The conversion of Unix paths for Windows has a Windows-only test that has not run yet. Not yet tried by moving the owner's library to another computer. Amends plan §2.4, §3.2, and §7.3.

## Context

The owner is moving from Linux to the new Windows build and wants to keep the library: descriptions, edits, tags, groups, and AI results. **Export library** already writes a copy of the database. Two things were missing:

- There was no way to open that copy in Mochi. Copying it by hand does not work across systems: every stored path key names the platform that wrote it, and Windows refuses a Unix key (by design, so a copied database fails loudly).
- Re-attaching the photo disks then rehashes every file. File IDs on the new computer never match the recorded ones (Windows volume serials and file IDs against Linux UUIDs and inodes), and only untrusted filesystems may reuse hashes by path (ADR 0031). For a large library on USB disks this takes hours.

## Decision

- **Import replaces the library at the next start.** **Settings → Library data → Import library…** asks for an export, checks it read-only (`PRAGMA quick_check`, Mochi's tables, a schema no newer than this build), and copies it to `library-import.sqlite` in the data folder, checked again after copying. Nothing changes until the user picks **Restart and import**, or until Mochi next starts. At startup, before the database opens, the current library is snapshotted to `backups/library-before-import-<unix seconds>.sqlite` with SQLite (so the WAL is included) and verified. Without a verified backup the import is dropped. The staged file then takes the library's place. If it cannot be opened, the backup is copied back. Merging two libraries is out of scope.
- **Adapting to this computer.** Once open and migrated:
  - If a folder root was written by another kind of system, every path is re-encoded: Unix keys are UTF-8 with `/`, Windows keys UTF-16 with `\`. Folder roots are converted with replacement characters, since they are only located again. Relative paths must convert exactly; those that cannot (non-UTF-8 bytes, or `\` in a Unix name on Windows) keep their old key and turn up missing on the first complete scan. File IDs, the hash identity cache, the cache, models, and Lightroom-under-Wine settings, model profiles, and runtime records are cleared, since none of them refer to this computer. Theme, analysis scope, and other settings stay.
  - In every import, queued scan, hashing, and preview jobs from the other computer are dropped, and ready previews whose files are not in this computer's cache are forgotten. Registering a file again on a rescan queues the preview its image is missing, as for a new image. Queued analysis jobs stay.
  - After the restart a message says what happened and what to do: locate each folder, or quick-rescan it.
- **Quick rescan.** Each online folder in Folders gets **Quick rescan** beside **Rescan**. In a quick scan, a file without a reusable identity hash reuses the hash recorded at the same source and relative path while its size and modification time in integer nanoseconds match, on any filesystem. This is the rule ADR 0031 applies to exFAT, extended to trusted filesystems for this scan only. The hash it reuses gets this computer's file ID, so later normal scans reuse by identity. Re-attach and Locate now queue a quick scan, since locations are stored relative to the root. A quick scan request is queued separately from a full one (`…:quick` idempotency key, `"quick": true` in the payload); older payloads without the flag are full scans.

## Consequences

- Moving to another computer means: export, install, import, restart, then **Locate folder…** for each folder. Only files whose size or modification time differ are read again.
- Quick rescan has ADR 0031's weakness on every disk: a file replaced in place by different content of the same size, with its modification time copied to the nanosecond, keeps its old hash. **Rescan** remains the full check. Modification times must agree across systems. NTFS and exFAT store UTC, and both Linux and Windows report them unchanged, but this has not been checked against the owner's disks.
- Previews are not part of the export, so a moved library makes every preview again, which takes as long as first indexing did. Copying the cache folder too would avoid that and is not offered.
- Imports replace everything. The backup is the only way back, by importing it.
- New commands: `import_library`, `cancel_library_import`, `restart_for_library_import`, `take_library_import`, and `quick_rescan_source`.
- Before claiming support: export the owner's Linux library, import it on Windows, locate a NTFS and an exFAT disk, and check that the quick scan reuses nearly every hash, that previews come back, and that edits, groups, and AI results are intact.
