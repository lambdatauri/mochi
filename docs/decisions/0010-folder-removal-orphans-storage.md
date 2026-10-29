# ADR 0010: Folder removal, orphaned files, storage folders, and database export

Status: accepted.

## Context

The owner asked to choose what happens to a folder's index when the folder is removed, to keep orphaned records that can be matched again, to see and change where models and the cache live, to export the database, to see each job's full context, and to fix a Library filter that came back after being cleared. The plan purged removed folders after confirmation, garbage-collected orphans after 30 days (never implemented), fixed downloads to `<Data>/models`, and described cache relocation without a flow.

## Decision

- **Removal modes.** `remove_source(id, mode)` deletes the source's locations in one immediate transaction. `keepOrphans` (the UI default) marks assets without a retained location orphaned and records `orphan_display_path` (migration 0010), since their location rows are gone. `deleteIndex` purges assets left with no location at all, cascading to previews, metadata, analyses, edits, projections, search, and group memberships; cached preview files are deleted after commit. Queued jobs for the source and purged assets are cancelled; handlers that meet a vanished source or asset complete instead of retrying. `get_source_removal_impact` gives the dialog its counts.
- **Orphans.** Orphans are kept indefinitely; the 30-day garbage collection is dropped. Identity stays the content hash, so a later location with the same BLAKE3 digest re-attaches the orphan and clears its orphan state. `LibraryFilter.include_orphaned` shows them; it is off by default.
- **Storage folders.** Settings stores chosen cache and models folders as hex-encoded native path keys. A move is reviewed first (`plan_storage_move` returns an id; the webview never sends a path), then pauses previews (cache only) and analysis, waits for the running preview or image, stops the runtime, copies every file and compares it byte for byte, switches the setting and repoints model profiles inside the moved folder in one transaction, optionally removes exactly the copied files, and restarts Mochi. Restarting avoids re-plumbing every component that holds the cache root. Before the switch the old folder stays authoritative; a failure or cancel removes what was copied. Links are refused, the target must be empty, and it must not overlap a source or the other managed folder, or contain the data folder. A chosen folder missing at startup falls back to the default with previews and analysis paused.
- **Export.** `export_database` writes a `VACUUM INTO` snapshot beside the destination and renames it into place, refusing targets inside the data folder.
- **Filter state.** The App owns the applied Library filter; the Library reports every change, so a cleared filter never returns, and filters otherwise survive navigation.

## Consequences

- Deleting an index is irreversible; the dialog says so and styles it as destructive.
- A chosen folder on a drive that never returns can be replaced only after its drive is back; recovering without it is future work.
- The exported database contains folder paths and file names.
