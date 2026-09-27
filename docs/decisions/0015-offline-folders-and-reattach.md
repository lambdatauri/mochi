# ADR 0015: Offline folders and re-attachment

Status: accepted.

## Context

The owner asked that Loupe notice when a folder is not present, for example because its disk is unplugged, not try to index it, show that the disk is missing, and let the user re-attach the folder when the disk returns under a different drive letter. Before this change a folder only went offline when a scan ran. Nothing checked folders at startup or while the app ran. Queued hash jobs for a missing folder failed and were dropped. The plan's "recognize removable volumes after drive-letter or mount-point changes" (§3.3) and "platform volume identity" on source records (§3.1) were not implemented: `library_sources.volume_id` existed but was never written.

The owner chose polling over OS device notifications. They also chose to detect a returned disk automatically, but to re-attach only after the user confirms, with a manual **Locate folder…** for every other case.

## Decision

- **Polling.** A source monitor in `loupe-app` checks every source root at startup, before the job runner starts, and then every 5 seconds.
  - Each check runs on the blocking pool with a 2-second timeout.
  - A source whose check has not answered is not checked again. A hung network share therefore cannot pile up blocked threads, and its state stays as it was.
  - OS device events (`WM_DEVICECHANGE`, udev, Disk Arbitration) were not used: they need code for each platform and a polling fallback for network shares anyway.
- **Transitions.**
  - An online root that is gone is marked unreachable. Its locations become `offline`, never `missing`, and its running hash jobs are interrupted back to the queue.
  - An offline root that is back at its recorded path is rescanned. Verified hashes are reused.
  - Marking a source unreachable does not advance `scan_generation`, unlike the offline outcome of a scan. The 5-second checks therefore never disturb scan idempotency keys or ADR 0012 progress.
- **Indexing waits.** The claim query skips `full_file_hashing` jobs of offline sources, as it does for paused sources, so they wait instead of failing. Scans of offline sources stay claimable, so a rescan can still bring the folder back.
- **Volume identity.** Migration 0013 adds `volume_relative_key` and `volume_label`. Every reachable scan records the volume id, its label, and the root relative to the volume's mount point.
  - **Windows:** the volume serial (`serial:xxxxxxxx`), read through `winapi-util` from a handle to the mount point. It changes only when the volume is formatted. The volume GUID was considered, but reading it needs `GetVolumeNameForVolumeMountPointW`, which means `unsafe` FFI outside the preview worker; the serial is readable with safe code.
  - **Linux:** the filesystem UUID from `/dev/disk/by-uuid`.
  - **macOS and volumes without an identity (network shares):** nothing is recorded, so only manual Locate is available.
- **Offline reason.**
  - *Disk not connected*: the recorded volume is not mounted, or, when no volume was recorded, no mounted volume contains the root.
  - *Folder not found*: the volume is mounted but the folder is not on it.
- **Re-attach candidate.** When the recorded volume is mounted at another mount point, the folder is looked for at `mount point + relative path`. The monitor offers it only when at least 80% of up to 20 sampled files are there with their recorded sizes. Reasons and candidates are an in-memory projection that each pass rebuilds; SQLite stays authoritative for availability.
- **Relocation.** `relocate_source` changes `path_key` and `display_path` in one immediate transaction. It refuses a root that equals or overlaps another source. File locations are stored relative to the root, so every record, analysis, edit, and group membership moves with the folder. A rescan follows.
  - **Re-attach** re-verifies the monitor's candidate.
  - **Locate folder…** uses the native folder picker. A chosen folder holding none of the sampled files asks for confirmation. The chosen path is kept in Rust, so the webview never supplies a path.
- **Interface.**
  - An offline row on the Folders screen shows its reason and the disk label. It offers **Re-attach** when a candidate was found and **Locate folder…** in place of **Rescan**.
  - The Library shows a notice when any folder is offline. The dashboard gained `offline_sources` for it.

## Consequences

- A disconnected folder is reported within about 5 seconds. Its images stay in the Library with saved previews and an offline badge.
- Folders indexed before this change record their volume on the next reachable scan. Until then, they can be re-attached only with Locate.
- A volume serial can collide or change after reformatting. The sample-file check and the user's confirmation guard against re-attaching to the wrong disk.
- A folder located anyway, although none of its files were found, loses those files on its next complete scan: they are marked missing and orphaned under the usual rules (ADR 0010).
- Filesystem watchers are still unimplemented; polling covers only availability, not file changes.
- The Windows behaviour has been type-checked for the Windows target but not yet tested on a native Windows machine.
