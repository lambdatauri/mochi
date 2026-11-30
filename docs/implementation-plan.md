# Mochi Rust-First Cross-Platform Implementation Plan

## 1. Product and technology decisions

Mochi will be a local-first desktop application for indexing, previewing, searching, and AI-categorizing RAW photography libraries without modifying original image files.

The MVP indexes proprietary RAW and DNG files in the Library, and TIFF exports (`.tif`, `.tiff`) as processed images in a separate Processed section; both are ordered by capture time, newest first (ADR 0034, ADR 0041). JPEG and HEIC indexing is deferred until after the MVP.

The implementation stack is:

- **Rust** for indexing, hashing, SQLite, jobs, caching, RAW processing orchestration, XMP synchronization, model management, inference, and platform integration.
- **Tauri 2** as the cross-platform desktop shell.
- **React, TypeScript, and Vite** for the shared user interface.
- **LibRaw** in an isolated worker process for RAW metadata and preview extraction.
- A managed **`llama.cpp` server sidecar** for local inference.
- **ONNX Runtime** in an isolated vision worker process for the opt-in scene and animal packs (§6.7, ADR 0029).
- **SQLite with FTS5** for the library index and text search.
- **BLAKE3-256 over the complete RAW file** as the canonical content identity.

The intended platform sequence is:

1. Windows 11 x64.
2. macOS on Apple Silicon using Metal.
3. Linux x64 using CPU, CUDA, or Vulkan.
4. Intel macOS and ARM64 Windows/Linux only if later demand justifies them.

Tauri uses the operating system webview rather than bundling Chromium: WebView2 on Windows, WKWebView on macOS, and WebKitGTK on Linux. Rust owns all trusted application logic. TypeScript is restricted to presentation and cannot directly access the filesystem, database, models, or child processes.

### 1.1 Identity and duplicate policy

A logical image is identified by:

```text
content_id = BLAKE3-256(all original file bytes)
```

The filename, folder, volume, timestamps, extension, and XMP sidecar are not part of this identity.

- Byte-identical files become one logical image with multiple physical locations.
- Preview generation and AI inference occur once per content hash.
- Renames, copies, and moves reuse the existing metadata and analysis.
- Library totals count unique logical images.
- The UI separately reports file copies and duplicate copies.
- A logical image remains available while at least one of its physical locations is online.
- Any byte change, including Lightroom embedding metadata into a DNG, produces a new logical asset. If the same location's new content yields a byte-identical generated preview, reuse its prior analysis under the new content hash while retaining both content identities and provenance. Do not reuse an analysis across unrelated locations based on preview equality alone. A separately validated image-data identity may replace this same-location rule after the MVP.
- A logical asset left with no retained location (after a relink, or when its folder is removed with **Keep as orphaned files**, §7.2) is marked orphaned. Its preview, analysis, edits, and group memberships are kept, it is hidden from the Library unless the user turns on **Show orphaned files**, and a later scan of any folder that finds a byte-identical file re-attaches it with all of its data (ADR 0010). Orphans are removed only when the user deletes a folder's index.

### 1.2 Lightroom interoperability policy

Mochi will interoperate with **Lightroom Classic through XMP**, not through Lightroom's undocumented `.lrcat` database.

- Automatically read Lightroom-compatible keywords from existing XMP sidecars.
- Read embedded XMP from DNG files where LibRaw exposes it.
- Offer source-level, opt-in write-back to XMP sidecars for proprietary RAW files.
- Preserve all existing XMP properties and keywords.
- Add Mochi tags. Deletions and renames made in Mochi propagate only to entries Mochi itself wrote (§4.2); Lightroom keywords are never removed or renamed.
- Never edit RAW, DNG, JPEG, TIFF, or PSD contents.
- Treat DNG keyword synchronization as import-only in the MVP because Lightroom normally embeds metadata into the DNG.
- Do not support Lightroom Cloud synchronization in the MVP.

Users whose keywords exist only in the Lightroom catalog must enable **Automatically Write Changes Into XMP** or invoke **Save Metadata to File** before Mochi can import them. Lightroom may require **Read Metadata from File** after Mochi writes new sidecar keywords.

Groups can also be opened in Lightroom Classic by reference through Mochi's own opt-in plug-in, which uses Adobe's Lua SDK (ADR 0030). Mochi writes a handoff file and starts Lightroom. The plug-in adds the originals where they are, reuses photographs already in the catalog, and gathers them in a collection named after the group. While the plug-in is installed, Mochi also keeps a list of its groups beside the handoff files, so a group can be chosen from inside Lightroom with **Open a Mochi Group…**. It only adds; nothing is synchronized back. Mochi still never reads or writes the catalog file.

Groups can likewise be opened in LightCraft, an open-source editor with its own catalog (ADR 0033). Mochi starts LightCraft on its own library (`Pictures/Mochi LightCraft Library`, without demo photos) with its local control channel on a loopback port and asks it to add the originals in place (`library.import`, `mode: "add"`) into an album named after the group inside a `Mochi` album folder; photographs LightCraft already has join the album. Mochi never reads or writes LightCraft's catalog files and never copies originals.

Images chosen in a library grid can be opened in either editor the same way from a tile's right-click menu, into a collection or album named **Opened from Mochi** inside the same `Mochi` set or folder (ADR 0035). They can also be opened as files in Photoshop or PhotoCraft, which have no catalog; RAW files go only to Photoshop (ADR 0039).

## 2. Application architecture

### 2.1 Workspace layout

Use a Cargo workspace containing:

- `mochi-app`: Tauri entry point, command registration, window lifecycle, and dependency composition.
- `mochi-core`: platform-independent domain types, traits, policies, and invalidation rules.
- `mochi-db`: SQLite repositories, migrations, FTS projection, and read models.
- `mochi-indexer`: discovery, hashing, reconciliation, and metadata extraction.
- `mochi-xmp`: secure XMP parsing, keyword mapping, merging, and backups.
- `mochi-jobs`: persistent queue, scheduling, retries, cancellation, and progress.
- `mochi-cache`: preview and artifact storage.
- `mochi-inference`: runtime/model manifests and inference providers.
- `mochi-platform`: Windows, macOS, and Linux adapters.
- `mochi-preview-worker`: isolated LibRaw executable.
- `mochi-vision-worker`: isolated ONNX Runtime executable for the vision packs (§6.7).
- `ui`: React and TypeScript frontend.

Use these primary dependencies:

- `tokio` for asynchronous orchestration.
- `rusqlite` with bundled SQLite and FTS5.
- `serde` and `serde_json` for IPC and worker protocols.
- `reqwest` with `rustls` for downloads and inference HTTP.
- `tracing` for structured logs.
- `thiserror` for typed library errors; use `anyhow` only at executable boundaries.
- `blake3` for content hashing.
- `sha2` for downloaded artifact verification.
- `uuid` for persistent identities.

Pin Rust and frontend dependencies in lockfiles. Audit licenses and known vulnerabilities in CI.

### 2.2 Core interfaces

Define platform-independent traits for:

- `SourceScanner`
- `ContentHasher`
- `FileIdentityProvider`
- `SourceAvailabilityMonitor`
- `MetadataReader`
- `XmpSynchronizer`
- `PreviewGenerator`
- `InferenceProvider`
- `ArtifactManager`
- `JobRepository`
- `CacheStore`
- `PlatformPaths`
- `CredentialStore`
- `ProcessSupervisor`
- `ApplicationUpdater`

Principal shared types include:

- `ContentHash { algorithm, digest, byte_length }`
- `FileLocatorFingerprint { platform_file_id, size, modified_at }`
- `FileLocation { source_id, relative_path, availability }`
- `PreviewDescriptor { content_hash, relative_path, sha256, dimensions, generator_version }`
- `Keyword { normalized_value, display_value, hierarchy, origins }`
- `AnalysisResult { description, tags, categories }`
- `InferenceProfile`
- `ProcessingState`
- `ProgressSnapshot`

Introduce each trait and crate when the active milestone needs it. `ApplicationUpdater` and `CredentialStore` are deferred until updates or authenticated endpoints are implemented.

Avoid platform conditionals in domain crates. Windows, macOS, and Linux behavior belongs behind traits in `mochi-platform`. Unsafe Rust is forbidden throughout the workspace except in the isolated LibRaw FFI module.

### 2.3 Platform adapters

| Capability | Windows | macOS | Linux |
|---|---|---|---|
| File identity | Volume GUID/serial and NTFS file ID | Device ID and inode/resource identity | Device ID and inode |
| Child cleanup | Windows Job Object | Process group | Child registry, killed at quit and at next launch (ADR 0027) |
| Credential storage | Credential Manager | Keychain | Secret Service |
| GPU paths | CUDA, Vulkan, CPU | Metal, CPU | CUDA, Vulkan, CPU |
| Source monitoring | Volume/device notifications | Disk Arbitration | udev/mount monitoring |
| Package | Signed NSIS installer | Signed/notarized app in DMG | AppImage initially |

Maintain a versioned supported-configuration matrix in the signed runtime manifest, with a bundled snapshot for offline startup. This is also the Linux distribution/backend matrix; do not maintain a second conflicting list. Each row names model and projector revisions, prompt version, OS/build and architecture, runtime/backend and artifact ID, tested CPU feature or GPU architecture/compute capability, minimum driver, RAM/VRAM or unified memory, disk requirement, run configuration, native test evidence, measured throughput, and status (`candidate`, `certified`, or `withdrawn`). Only a row with completed native package and inference smoke tests is `certified`. A matching device is eligible for a local probe, not automatically certified; unknown devices are shown as unverified. Do not claim a GPU or backend supported from its marketing name alone. Default Bonsai support rows cover its tested Prism ML runtime backends; Vulkan for Custom GGUF on upstream `llama.cpp` is a separate, unverified path until tested.

At startup, `mochi-platform` reports `PlatformCapabilities`: OS/build and architecture, CPU feature flags and total/available RAM, every GPU's vendor/device ID, driver, compute capability or API level, available VRAM or unified-memory budget, power state, and free artifact/cache space where the OS exposes them. Unknown values stay unknown, never silently pass a minimum. Rust compares these capabilities with signed rows. An unverified device may be probed only after explicit opt-in; a known device below a minimum is disabled with a reason. After download consent and disk preflight, verify the manifest and artifacts, then run bounded health, model-list, backend-offload, and bundled licensed-image probes before activation. Store probe results in SQLite keyed by capability fingerprint, matrix version, artifact, model/projector, prompt, and app version. Re-probe after any of those inputs changes or repeated runtime failures. A separately verified CPU runtime must be installed before activating a GPU profile so CPU fallback stays available. External servers undergo health/model/vision probes but remain labeled unverified. Show the measured local processing rate, updated with sustained processing data, and estimated time for the pending library so users can choose a backend.

Resolve application paths through `PlatformPaths`:

| Data | Windows | macOS | Linux |
|---|---|---|---|
| Database/settings | `%LOCALAPPDATA%\Mochi\Data` | `~/Library/Application Support/Mochi` | `$XDG_DATA_HOME/mochi` |
| Cache | `%LOCALAPPDATA%\Mochi\Cache` | `~/Library/Caches/Mochi` | `$XDG_CACHE_HOME/mochi` |
| Logs | `%LOCALAPPDATA%\Mochi\Logs` | `~/Library/Logs/Mochi` | `$XDG_STATE_HOME/mochi` |

Use documented home-directory fallbacks when XDG variables are unset. Persist cache-relative paths rather than native absolute cache paths.

Mochi was previously named Loupe. When the Mochi data folder does not exist but the Loupe one (`Loupe` / `loupe` in the same locations) does, use the whole Loupe layout so an existing library, its caches, and recorded model paths keep working. While it does, offer once per launch to rename the Loupe folders: the next launch renames each folder in place before opening any of them, puts every folder back if one rename fails, and repoints model profiles that lived in the data folder (ADR 0021).

### 2.4 Tauri IPC and frontend security

The React frontend receives no general filesystem or shell permissions. Expose narrow typed Tauri commands such as:

- `get_dashboard`
- `list_assets`
- `get_asset`
- `add_source`
- `remove_source`, `get_source_removal_impact`
- `rescan_source`, `quick_rescan_source` (ADR 0036)
- `set_source_indexing_paused` (per-folder scan and hash pause, ADR 0012)
- `pause_processing`
- `resume_processing`
- `pause_analysis`
- `resume_analysis`
- `list_jobs`
- `retry_failed`
- `get_settings`
- `update_settings`
- `list_model_profiles`
- `activate_model`
- `install_artifact`
- `cancel_download`
- `reprocess_existing`
- `analyze_assets`
- `cancel_analysis`
- `list_analysis_batches`
- `list_analysis_plugins`, `set_analysis_plugin_enabled`, `run_analysis_plugin` (ADR 0025)
- `list_ai_packs`, `install_ai_pack`, `set_ai_pack_enabled`, `remove_ai_pack`, `run_ai_pack` (§6.7)
- `list_places`, `save_place`, `delete_place`, `set_folder_place`, `set_group_place` (§6.7)
- `get_library_facets`
- `list_groups`, `get_group`, `create_group`, `rename_group`, `delete_group`, `add_to_group`, `remove_from_group`, `set_group_tags`
- `get_system_capabilities`
- `get_storage`, `plan_storage_move`, `start_storage_move`, `cancel_storage_move`, `export_database`, `import_library`, `cancel_library_import`, `restart_for_library_import`, `take_library_import` (ADR 0036)
- `get_lightroom_plugin`, `install_lightroom_plugin`, `remove_lightroom_plugin`, `open_group_in_lightroom` (ADR 0030), `open_assets_in_lightroom` (ADR 0035)
- `get_lightcraft`, `open_group_in_lightcraft`, `cancel_lightcraft_handoff` (ADR 0033), `open_assets_in_lightcraft` (ADR 0035)
- `get_pixel_editors`, `open_assets_in_editor` (ADR 0039)
- `set_description`
- `revert_description`
- `edit_asset_tags`
- `edit_asset_categories`
- `bulk_edit`
- `undo_bulk_edit`
- `list_keywords`
- `preview_rule_impact`
- `create_vocabulary_rule`
- `delete_vocabulary_rule`
- `set_source_analysis_mode`
- `set_xmp_writeback`
- `sync_xmp`
- `restore_xmp_backup`

Generate matching TypeScript request/response definitions from Rust IPC types or verify both sides against a shared schema in CI.

Publish throttled Tauri events for progress, source availability, download progress, and runtime state. Events tell the frontend to refresh; SQLite remains authoritative.

Serve previews through a custom `mochi-preview://<asset-id>` protocol. Rust resolves the asset ID through SQLite and returns only the registered preview, so the webview never receives arbitrary local paths.

Apply a strict Content Security Policy:

- No remote scripts or inline script execution.
- No arbitrary navigation.
- Network access only through Rust commands.
- Development tools disabled in production.
- Tauri capabilities explicitly scoped per window.

Use React and TypeScript in strict mode, Vite for builds, TanStack Virtual for the image grid, a small store for transient UI state, Vitest and Testing Library for components, and Playwright for critical packaged-app flows. Domain rules remain in Rust.

## 3. Database, indexing, hashing, and metadata

### 3.1 SQLite design

Use one serialized writer actor, WAL mode, foreign keys, busy timeouts, embedded SQL migrations, batched writes, and a small read-connection pool with keyset pagination.

Store lossless native path keys produced by `mochi-platform` as BLOBs for source/location identity, plus separate display strings for the UI. Never identify a path by lossy UTF-8 conversion; path comparison and case behavior belong in platform adapters.

Principal tables:

- `library_sources`
  - Source path, canonical path, platform volume identity, availability, XMP write-back setting, AI analysis mode (`manual` or `automatic`), scan generation, and timestamps.
- `content_assets`
  - Logical image ID, BLAKE3 digest, byte length, discovery time, RAW metadata, and aggregate availability.
  - Media kind (`raw` or `processed`, from the first registering location's extension) and `taken_at`, the capture time or else the original's modification time, which orders the Library and Processed sections (ADR 0034, ADR 0041).
  - Unique constraint on `(hash_algorithm, content_hash, byte_length)`.
- `file_locations`
  - Logical asset, source, relative/canonical path, file identity, size, timestamps, last-seen generation, availability, and sidecar path.
- `location_hash_cache`
  - Platform file identity, size, modification time, content hash, and verification time.
- `previews`
  - Content asset, generator version, cache-relative path, SHA-256, dimensions, status, timestamps, and error.
- `model_profiles`
  - Preset/custom/server identity and runtime requirements.
- `analyses`
  - Content asset, preview hash, model identity, prompt version, structured result, status, duration, attempts, and error.
- `plugin_results`
  - Content asset, analysis plugin, result version, model identity, scores, and duration (§6.6).
- `asset_embeddings`
  - Content asset, vision model identity, preprocessing version, half-precision vector, and preview hash as provenance (§6.7).
- `animal_detections` and `species_results`
  - Per content asset and detector: boxes and confidence; per box and classifier: ranked taxa and scores (§6.7).
- `places`, `folder_places`, `group_places`
  - User places, captive or wild, with a species list or region, and their assignment to folders and groups (§6.7).
- `keywords`
  - Normalized and display forms plus optional hierarchy.
- `asset_keywords`
  - Derived projection (§6.5): asset, keyword, origin (`lightroom_xmp`, `loupe_ai`, or `loupe_user`), and timestamps. Never edited directly.
- `asset_description_overrides`, `asset_tag_edits`, `asset_category_edits`
  - Per-logical-asset user edit layer (§6.5).
- `vocabulary_rules`
  - Library-wide `map`, `block`, and `hide` rules (§6.5).
- `bulk_edit_batches`
  - The most recent bulk edit and the prior state of every row it changed, for undo.
- `location_keywords`
  - Keywords imported from each location's XMP, preserving provenance when duplicate copies have different sidecars.
- `categories` and `asset_categories` (derived projection, like `asset_keywords`).
- `xmp_states`
  - Location, last-read hash, modification time, last-write hash, status, and conflict/error.
- `xmp_write_ledger`
  - Per location: each entry Mochi wrote, whether the value pre-existed, and whether it is externally removed or externally re-added (§4.2).
- `search_documents` plus an external-content FTS5 index.
- `jobs`, `artifact_installations`, `settings`, and `schema_migrations`.
- `capability_probes`, keyed by capability fingerprint, signed matrix version, artifact/model/projector identity, prompt version, app version, and backend; retain outcome, timing, timestamp, and diagnostic.

Do not add a vector database. Image embeddings for the opt-in scene pack are stored in SQLite and compared in memory (§6.7, ADR 0029).

### 3.2 Full-content hashing

The discovery pipeline is:

```text
discover location
  -> reuse or calculate full hash
  -> attach to or create logical asset
  -> read metadata and XMP
  -> generate preview
  -> run inference (automatic sources, or when the user requests it)
  -> update search projection
```

For each newly discovered location:

1. Read size, modification time, and platform file identity.
2. Reuse a verified hash when the same trustworthy local physical identity, size, and modification time are already recorded. Include a volume identity that survives remounting (Windows volume serial, Linux filesystem UUID) and an available creation/change token in the fingerprint; [file IDs can be recycled](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/ns-fileapi-by_handle_file_information). On a local disk whose file IDs are unreliable (FAT, exFAT, NTFS through ntfs-3g), reuse instead the hash recorded for the retained location at the same source and relative path while its size and modification time still match (ADR 0031). Network and FUSE sources, and every other uncertain case, hash the full file. A **Quick rescan**, chosen per folder and used after Re-attach and Locate, reuses the hash recorded at the same relative path while size and modification time match on any disk, including where file IDs changed, such as after importing a library on another computer (ADR 0036).
3. Otherwise open the original read-only and stream every byte through BLAKE3.
4. Capture size and modification time before and after hashing.
5. If either changes during hashing, discard the result and retry later.
6. Upsert the logical asset by BLAKE3 digest and byte length.
7. Attach the physical location to that logical asset.
8. Reuse an existing preview and analysis when the content identity already exists.

Ordering is per asset: each location moves through hash, preview, and inference independently. Inference never waits for the whole library to finish hashing.

AI analysis is user-scoped (§7.4). Hashing, metadata/XMP import, preview generation, and search projection always run automatically. An analysis job is created only when the asset has a location in a source whose analysis mode is `automatic`, or when the user requests analysis for a scope that contains it. A duplicate discovered later attaches to the existing logical asset and reuses its work.

Before its hash is known, a discovered location is shown in the UI as a provisional entry. Provisional entries are a presentation state only. They carry no logical identity, are excluded from unique-image statistics, and trigger no preview or inference.

Use a bounded buffer with source-aware concurrency:

- Hashing and preview generation share one background budget that scales with the computer: by default one slot per two logical CPUs, rounded up and at least two, so background work uses about half the processor (ADR 0022, ADR 0028). While either kind waits with nothing running, the other cannot take the last free slot.
- At most one hash stream per physical volume that is rotational or whose medium the platform does not report; a solid-state volume may use every stream (ADR 0016, ADR 0022).
- The budget is configurable in Settings (**Background work**) from one up to the number of logical CPUs, and a change applies to work in progress. While AI analysis runs a request on the CPU, the budget shrinks to two.
- Each stream reads the next buffer while the previous one is hashed.
- Progress reported per folder as files hashed out of files found, with a percentage (ADR 0012); byte progress is future work.
- Pause/resume per folder, persisted across restarts, with every completed hash persisted immediately (ADR 0012).

A timestamp change forces rehashing but not automatic AI invalidation. If the complete content hash is unchanged, reuse the existing preview and analysis. If it changes, relink the location to the new logical asset.

Hard links with the same platform identity may reuse a verified hash immediately. BLAKE3-256 collision risk is accepted as negligible; byte length remains part of the uniqueness constraint.

### 3.3 Source scanning and reconciliation

- Accept multiple folders and mounted disk roots.
- Scan recursively without following symbolic links, junctions, or reparse points by default.
- Reject overlapping source roots in the MVP. A file reachable through two source roots must not be counted as two copies.
- Recognize common LibRaw-compatible RAW extensions and validate candidates through LibRaw.
- Open originals read-only and never create XMP unless write-back is explicitly enabled.
- Use scan generations to reconcile missing locations.
- Do not mark individual files missing when the entire source is unavailable.
- Recognize removable volumes after drive-letter or mount-point changes. Record each source's volume identity (Windows volume serial, Linux filesystem UUID) and its path relative to the mount point. Check source roots at startup and every 5 seconds: an unreachable root marks the source offline without advancing its scan generation, and its hash jobs wait in the queue. A root back at its recorded path is rescanned. A recorded volume mounted elsewhere is offered for re-attachment when at least 80% of up to 20 sampled files are found there. Re-attaching, or locating the folder by hand, keeps every record of the source (ADR 0015).
- Use filesystem watchers for responsiveness, but treat full scans as authoritative.
- Retain a logical asset when one location disappears but another copy remains.
- Retain metadata and previews as offline when every location is unavailable.
- Network sources (SMB/NAS) are allowed but labeled experimental. They are scan-only (no watchers), read-only for XMP write-back, and fully rehashed on reconciliation unless a future adapter establishes a trustworthy stable identity. Relative path, size, and modification time never authorize hash reuse on a network source; [network file information may be partial](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle).
- Skip cloud-sync placeholders (OneDrive Files On-Demand, Dropbox, iCloud dataless files) by default, because reading them makes the sync client download the whole file. Detect them through platform attributes such as `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` and `FILE_ATTRIBUTE_OFFLINE`, report the skipped count, and offer a per-source opt-in to download and index them.
- If a RAW's camera is not supported by LibRaw yet, the MVP keeps its location and content identity but reports its preview as `unsupported`; LibRaw rejects such files before exposing an embedded preview (ADR 0006). Embedded-preview-only support may be added after the MVP.

### 3.4 Statistics

Display:

- **Unique images:** logical content assets with at least one retained location.
- **File copies:** retained file paths, including hard links; this measures indexed locations, not independent disk storage.
- **Duplicate copies:** file copies minus unique images.
- **Processed:** unique images with any completed analysis, including analyses from a previously active model.
- **Analyzed with older model:** processed images whose analysis does not come from the active model.
- **Unprocessed:** unique images without a completed analysis, split into **queued for analysis** and **not requested**.
- **Offline images:** unique images for which every known location is unavailable.
- **Processing progress:** processed unique images divided by total unique images.

The detail view lists every location, source, availability state, and XMP synchronization status.

## 4. Lightroom/XMP synchronization

### 4.1 Import

For each physical location:

1. Look for an adjacent sidecar named `IMG.xmp` (Lightroom convention) or `IMG.EXT.xmp` (darktable convention). When both exist, import both and record each as separate provenance. When a RAW and a JPEG share a basename, the sidecar belongs to the RAW.
2. For DNG, also read embedded XMP exposed by the metadata layer.
3. Parse XML with DTD and external-entity processing disabled.
4. Import flat keywords from the Dublin Core subject list.
5. Import Lightroom hierarchical keywords when present.
6. Normalize keywords for search while preserving their spelling and hierarchy for display/export.
7. Store location-level provenance.
8. Recompute the logical asset's effective keywords through the §6.5 projection.

A sidecar change updates keywords and search projection only. It does not invalidate the preview or AI analysis.

### 4.2 Write-back

XMP write-back is disabled by default and enabled per source. For every online proprietary RAW location in an enabled source:

- Preserve existing namespaces, develop settings, ratings, labels, copyright, and keywords.
- Never touch `.acr` sidecars.
- Write only the `IMG.xmp` (Lightroom convention) sidecar.
- Add hierarchical entries as `Mochi|AI|<tag>`, `Mochi|User|<tag>`, and `Mochi|Category|<category>`, plus only the minimum flat entries Lightroom requires to display them. A per-source setting can also add Mochi tags to the flat `dc:subject` list.
- Record every entry Mochi writes per location in `xmp_write_ledger`, including whether the value already existed before Mochi wrote it.
- Each sync compares the desired Mochi entries (from the §6.5 projection) with the sidecar:
  - **Add** desired entries that are absent and not marked externally removed.
  - **Remove** ledger entries that are still present, no longer desired, and did not pre-exist. Only `Mochi|` hierarchical entries and flat values Mochi added are removable.
  - **Flat-value guard:** never remove a flat value if any non-Mochi hierarchical keyword or any pre-existing value has the same text.
  - **Externally removed:** if a Mochi entry disappears from the sidecar (user removal, or Lightroom's automatic XMP write), never re-add it. An explicit user "add tag" in Mochi clears the mark.
  - **Externally re-added:** if an entry Mochi removed reappears (for example, Lightroom's catalog restored it), stop managing it: drop it from the ledger, never remove it again, and show it as "kept by Lightroom". Together with the previous rule, this prevents write loops with Lightroom's **Automatically Write Changes Into XMP**.
- Never remove or rename existing Lightroom keywords. Hiding a Lightroom keyword in Mochi never changes XMP.
- Coalesce per-image edits per location with a 5-second debounce. Bulk edits and vocabulary rules queue per-location writes in chunks and show the number of affected sidecars before confirmation.
- Lightroom applies Mochi's removals and renames only after **Read Metadata from File**, as with additions; say so in the XMP settings.
- Do not write Mochi's generated description into Lightroom metadata in the MVP.
- If no sidecar exists, create a minimal valid XMP sidecar containing only required namespaces and Mochi keywords.
- If a source is read-only, mark export pending/error without affecting indexing.
- Refuse write-back on network sources, cloud placeholders, symbolic links, and filesystems where safe same-directory replacement and verified backup cannot be established. Import remains available.

For byte-identical content with multiple locations, write to every online location whose source has XMP write-back enabled. Disabled or read-only sources remain unchanged.

Candidate safe-write sequence for an existing sidecar:

1. Read and hash the current sidecar.
2. Parse and create the merged document while preserving unknown semantic content.
3. Copy the previous sidecar into Mochi's application-data backup store and verify the copy.
4. Write and flush a temporary file in the same directory.
5. Immediately before replacement, verify that hash, timestamp, and file identity still match. If any value changed, discard the merge and re-read.
6. Atomically replace the sidecar and flush its containing directory where supported. Refuse the write if the filesystem cannot provide a safe replacement; do not fall back to delete-then-create.
7. Keep the last three versions per location for 30 days and expose an undo action.

If no sidecar exists, create it without overwriting a sidecar another process created in the meantime. The sequence above is only optimistic conflict detection: an external writer can race after the final check, and the backup may not contain that writer's new edit. Atomic [Windows replacement](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilea) or [POSIX rename](https://man7.org/linux/man-pages/man2/rename.2.html) does not by itself provide a compare-and-swap of the old content. Require native, platform-specific tests proving no lost update with supported Lightroom behavior before enabling write-back. If an enforceable protocol is unavailable, ship import-only on that platform; do not use the optimistic sequence as a fallback. Tell users to close Lightroom and other metadata writers during Mochi export even on platforms where write-back passes the gate.

If XMP is malformed or cannot be merged safely, import any readable keywords but refuse write-back and surface a diagnostic. Never replace malformed XMP with a newly generated file.

## 5. RAW previews and cache

### 5.1 LibRaw worker

Build and pin LibRaw for:

- `x86_64-pc-windows-msvc`
- `aarch64-apple-darwin`
- `x86_64-unknown-linux-gnu`

The isolated worker communicates using newline-delimited JSON over standard input/output.

For each unique content asset:

1. Select an available physical location.
2. Extract the largest embedded preview.
3. Apply orientation and convert to sRGB.
4. If the preview is missing, unsupported, corrupt, or below 1024 pixels on its long edge, perform a half-resolution demosaic with camera white balance.
5. Resize without upscaling to a maximum 1536-pixel long edge.
6. Encode 8-bit sRGB lossy WebP at quality 80 through libwebp (ADR 0011). Previews made before WebP are JPEG at quality 85; a persisted, low-priority `preview_conversion` job re-encodes each cached JPEG to WebP beside it (so offline images convert too), switches the preview record only if it still names that JPEG, and then deletes the JPEG. A JPEG that cannot be converted keeps working.
7. Write to a temporary file, calculate SHA-256, and atomically move it into the cache.
8. Generate a grid thumbnail at a 320-pixel long edge from the same decoded image and store it alongside the preview.

Processed images (TIFF, ADR 0034) skip LibRaw: the same worker decodes the full image with a pure-Rust TIFF decoder under the same limits, reads EXIF for capture metadata and orientation, and continues from step 5. The request names the kind, decided by the copy's extension, and the preview origin is `decoded`.

Preview cache keys contain the content hash and preview-generator version. If one duplicate location is offline or corrupt, retry from another location with the same hash.

Preview workers take slots from the background budget shared with hashing (§3.2) and count toward the per-volume read limits. They are also capped at one per 512 MB of available memory (ADR 0028). Enforce per-file time and memory limits, and restart a worker after a native crash without terminating the UI.

### 5.2 Cache lifecycle

The configurable cache contains:

- `previews/`
- `models/`
- `runtimes/`
- `downloads/`

Defaults:

- Previews and thumbnails are disposable, named by the RAW content hash, and regenerable from any online location.
- The cache lives in the platform cache directory from `PlatformPaths` by default. Users can choose another preview folder in Settings through the relocation flow below. Refuse a folder inside or overlapping a library source. Warn when the folder is an OS temp directory or on removable media.
- Preview limit defaults to 50 GB or 10% of free space, whichever is smaller; adjustable or unlimited.
- LRU eviction only for previews and thumbnails. Previews for offline images may be evicted too; they regenerate when a location reconnects.
- Never automatically remove the active model or runtime.
- Pause cache writes and downloads below 2 GB free space.
- Relocate the cache, or the folder for downloaded models (default `<Data>/models`, ADR 0009), through copy, byte-for-byte verification, atomic setting switch, optional removal of the copied files from the old folder, and an application restart (ADR 0010). The target must be empty and must not overlap a library source, the other managed folder, or contain the data folder. If a chosen folder is missing at startup, the default is used for that launch with preview generation and analysis paused. The data folder holding the database does not move.
- Reconcile stale temporary and orphaned files at startup.
- Clearing or regenerating a preview never invalidates completed analysis, even when the regenerated preview's bytes differ.

## 6. Local inference and model management

Use a Mochi-managed `llama-server` sidecar downloaded on demand. Do not link `llama.cpp` into the Tauri process.

| Runtime | Windows x64 | macOS arm64 | Linux x64 |
|---|---|---|---|
| Bonsai fork | CUDA, CPU | Metal, CPU | CUDA, CPU |
| Upstream `llama.cpp` | CUDA, Vulkan, CPU | Metal, CPU | CUDA, Vulkan, CPU |

On Linux the pinned Bonsai CUDA build ships no CUDA libraries and loads the system CUDA toolkit. Mochi offers it only when the loader can find the libraries that pin names (ADR 0018).

### 6.1 Model profiles

- **Qwen3-VL 2B default (ADR 0037):** official [Qwen3-VL 2B Instruct GGUF](https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct-GGUF), Q4_K_M with the Q8_0 vision projector, at a 512-token image cap.
- **Qwen3-VL 4B:** the same family at Q4_K_M, offered as the more precise choice; about 1.5 times slower.
- **Bonsai 27B:** publisher [Bonsai 27B Q1 GGUF and matching Q8 vision projector](https://huggingface.co/prism-ml/Bonsai-27B-gguf), the first default (ADR 0004), kept for existing setups. Smaller Bonsai text-only models do not satisfy the vision gate.
- All pinned models run on the pinned [Prism ML `llama.cpp` fork](https://github.com/PrismML-Eng/llama.cpp) runtime. Each pin carries its image-token cap, reference CPU and CUDA rates, and the GPU memory it needs. Without an explicit choice, the active model is the first set-up pinned model in the order above; a model downloaded from its Settings card becomes active.
- **Custom GGUF:** user-selected local model and projector referenced in place and capability-tested.
- **External server:** advanced loopback OpenAI-compatible endpoint and model name.

Before the main UI implementation, complete a feasibility gate proving:

1. Bonsai image inference through `llama-server` on Windows CPU.
2. Bonsai image inference on Windows CUDA.
3. Structured output with the planned prompt.
4. Measured preview-to-result throughput on representative photographs for every configuration proposed as supported.
5. Apple Silicon Metal compatibility before the macOS release.

Gate pass criteria:

- Generate the first supported-configuration candidates from available native hardware and runtime requirements. Measure from a ready JPEG preview to validated result on the same image set for CPU and CUDA; report model cold-start and RAW preview generation separately. Publish median, 95th-percentile, and sustained images/hour for each validated row, along with estimated time for 10,000 images. Do not infer a universal rate from one GPU or CPU.
- Freeze at least 50 licensed representative images and the scoring rubric before testing. The project owner scores each image for description accuracy 0–2, tag relevance 0–2, and hallucination yes/no. Pass requires a mean score of at least 1.5 on both scales and hallucinations in at most 5% of images.
- CPU remains available when inference is valid and quality passes, even if its measured rate is slow; label the measured rate in the UI. Windows CUDA support may be claimed independently after its native gate passes.
- The gate blocks only inference-dependent work. Hashing, SQLite, indexing, and XMP crates may proceed in parallel.

Run Windows CPU and CUDA checks in native Windows builds; WSL results are diagnostic only. Keep the full UI and end-to-end processing pipeline behind the gate, while independent core crates may progress.

Keep the gate evidence reproducible: pin the model and projector revision, runtime source commit, artifact sizes and SHA-256, prompt version, test image set, hardware and driver, run configuration, per-image timings, validation failures, and human quality scores. A successful API response or valid JSON alone does not pass the gate.

Do not silently substitute another model if the default's required vision path fails. Change the default only through a plan amendment and a release-gate ADR, as ADR 0037 did for Qwen3-VL 2B.

### 6.2 Runtime lifecycle

- Bind to `127.0.0.1` on a random port.
- Generate a per-launch bearer token.
- Launch in a Windows Job Object. On Linux, record the runtime in a child registry, kill it when Mochi quits, and kill any a crash left running at the next launch, only while it still runs the recorded program (ADR 0027).
- Load one model and process one image at a time, with that model's pinned `--image-max-tokens` cap.
- Send preview bytes as a data URL. The runtime cannot decode WebP, so a WebP preview is decoded in Rust and sent as lossless PNG; a not-yet-converted JPEG is sent unchanged (ADR 0011).
- Terminate the sidecar with Mochi.
- Retry one failed GPU initialization using CPU, and show a persistent banner stating the fallback and its reason.
- Install and probe the separate CPU runtime artifact before enabling a GPU profile; a CUDA binary started with zero GPU layers is not assumed to be the tested CPU fallback.
- Pause inference on battery power by default. Prevent system sleep while processing only when the user opts in.
- Sanitize runtime logs before display.

Restrict external endpoints to loopback in the MVP. Store credentials in the platform credential store and run health, model-list, and multimodal probes before activation.

### 6.3 Artifact management

Use a signed manifest containing:

- Artifact ID and version.
- OS, architecture, and backend.
- Compatible model identities.
- Source commit and license.
- URL, compressed and expanded sizes, and SHA-256.
- Minimum driver/capability requirements.
- Known-good rollback version.
- The versioned supported-configuration rows and their native release evidence, including the tested model/projector and run settings.

Mochi CI builds each `llama-server` runtime from its pinned source commit, signs it with the Mochi code-signing certificate, and hosts it on GitHub Releases. CUDA runtime libraries are bundled in the CUDA artifact after confirming NVIDIA redistribution licence terms.

Sign the manifest with an offline ed25519 (minisign) key whose public key is compiled into the application. Rotate by shipping an application version that trusts both the old and new keys.

Require consent before large downloads. Support disk-space preflight, resume, cancellation, verification, staged extraction, smoke testing, atomic activation, and rollback. Never silently replace a model or trigger library-wide reprocessing.

### 6.4 Analysis schema

Use prompt schema `loupe-photo-v3` (ADR 0004 records why v1 and v2 were replaced):

```json
{
  "description": "One or two objective sentences.",
  "tags": ["5–12 distinct lowercase searchable tags"],
  "categories": ["1–3 controlled category IDs"]
}
```

Controlled categories:

```text
people, animals, nature, landscape, architecture, interiors, street,
travel, events, sports, food, product, vehicles, art-abstract,
documents, other
```

The prompt defines each category in one line (for example, `interiors` is indoor spaces only, and `nature` counts the sky only as a main subject). It asks for tags naming distinct visible things, and names a species, celestial object, or season only when it is unmistakable. The exact text lives with the harness in `scripts/feasibility_gate.py` until `mochi-inference` owns it.

Use temperature `0.1`, a 256-token output limit, and direct/non-thinking mode when supported. Validate in Rust. Trim and lowercase tags, turn underscores into spaces, collapse whitespace, and deduplicate them. Reject unknown categories, deduplicate the rest, and drop `other` whenever another category is present. Retry malformed output once.

An analysis is keyed by:

```text
content hash + model identity + prompt version
```

The preview hash is recorded as provenance only.

Changing the active model affects future work. Existing analyses remain valid until the user explicitly chooses to reprocess them.

### 6.5 Editing descriptions, tags, and categories

Users can edit AI results per image and in bulk, generate analysis on demand (§7.4), and administer the tag vocabulary. Rust owns every rule below; the frontend sends edit commands and renders the projection it gets back.

**Layers.** `analyses` rows are immutable per analysis key; the newest completed analysis of an asset is its current analysis. User edits live in a separate layer keyed by logical asset, so every duplicate copy shares them:

- `asset_description_overrides`: when present, replaces the AI description. **Revert to AI** deletes it.
- `asset_tag_edits (asset, keyword, op)`, where `op` is `add` or `remove`, one row per asset and keyword. `remove` on an AI tag drops it; `remove` on a Lightroom keyword hides it locally and never touches XMP.
- `asset_category_edits (asset, category, op)`, restricted to the controlled categories. The effective set must contain 1–3 categories.
- `vocabulary_rules (kind, source, target)`: `map` renames or merges a Mochi tag into another (Mochi AI and user tags only), `block` drops a keyword from AI output, and `hide` hides a Lightroom keyword library-wide. `map` chains resolve transitively; cycles are rejected.

**Projection.** `asset_keywords`, `asset_categories`, and `search_documents` are derived:

- Lightroom keywords, minus `hide` rules and per-image removes;
- plus current-analysis AI tags and enabled analysis-plugin tags (§6.6), after `map`, minus `block`, minus per-image removes;
- plus user-added tags, after `map`.

The description is the override when present, otherwise the AI description. Each keyword keeps its origin for display. User-added tags are normalized like AI tags (§6.4); Lightroom keywords keep their spelling.

**Edits always win.** Re-analysis replaces only the AI layer. Every user edit survives re-analysis with the same or a different model.

**Recomputation.** A per-image edit recomputes that asset's projection in the same transaction. A vocabulary rule creates a persisted, idempotent recompute job that processes affected assets in batches through the keyword index; search may show the prior projection until a batch reaches an asset.

**Bulk edits.** `bulk_edit` adds or removes tags, sets or unsets categories, or clears description overrides for the same scopes as `analyze_assets`, plus the current search and filters. Scopes are resolved in Rust and frozen at request time. Up to 500 assets apply in one transaction; larger scopes run as a persisted job in chunks of 500. The most recent bulk edit records the prior state of every row it changed, and `undo_bulk_edit` restores it exactly. Only one level of bulk undo is kept.

### 6.6 Analysis plugins

An analysis plugin is a built-in follow-up that runs when an image's current analysis tags trigger it (ADR 0025). The registry lives in `mochi-core`; Mochi loads no third-party plugin code.

- A **question plugin** asks the active model a fixed set of yes/no questions in one request and reads the probability of `true` for each from the token log-probabilities. Per-question cutoffs turn probabilities into tags. It runs as a persisted `ai_plugin` job on its own single worker, paused and cancelled with AI analysis.
- A **computed plugin** derives tags from stored metadata without a model. It runs in the transaction that records the analysis.
- `aurora` asks whether an aurora is visible and whether it is green or red, and tags `green aurora` and `red aurora`. `moon` tags one of eight Moon phases from the capture time.
- `aurora` moves to the scene pack (§6.7, ADR 0029). It stays available until the scene pack ships; while both are enabled, the plugin's tags are hidden.
- `plugin_results` stores scores keyed by asset, plugin, result version, and model identity. Tags are derived in the §6.5 projection, so a cutoff change needs no new model run. A plugin's tags count only while it is enabled and the current analysis still triggers it.
- Recording an analysis queues the plugins it triggers. Adding, changing, enabling, or disabling a plugin never queues work by itself; **Run on analyzed images** in Settings does.

### 6.7 Vision packs

AI features are opt-in packs (ADR 0029). Mochi indexes, previews, and searches text with none enabled. Each pack is off by default and has its own consent, download, verification, and **Remove** (§6.3):

| Pack | Models | Adds | Requires |
|---|---|---|---|
| Scene tags & search | SigLIP 2 ViT-B/16-256 image and text encoders | Scene and aurora tags, search by meaning | – |
| Animal identification | Animal detector, BioCLIP 2 image encoder, trimmed species table | Animal, group, and species tags | Scene pack |
| Descriptions | Qwen3-VL 2B by default, or another pinned model (§6.1–6.6) | Description, tags, categories, question plugins | – |

Turning a pack off hides its tags through the §6.5 projection and keeps its stored results, so turning it on again needs no re-run. **Remove** deletes its artifacts and results.

**Runtime.** The scene and animal models run in ONNX Runtime inside `mochi-vision-worker`, a supervised process that talks newline-delimited JSON over stdio and is restarted after a crash, like the LibRaw worker. It is never linked into the Tauri process. The CPU execution provider is always available; a GPU provider is offered only after its own native gate. Models and the ONNX Runtime library are pinned and verified as runtime artifacts (§6.3): the scene model comes from onnx-community's export of `google/siglip2-base-patch16-256` at a pinned revision, with an identical archived copy as a fallback, and ONNX Runtime is Microsoft's official CPU build (ADR 0029).

**Scene pack.**

- Each logical asset is embedded once per model from its preview and stored in `asset_embeddings`. Clearing or regenerating a preview does not invalidate it.
- A versioned, built-in concept set lists each tag's text prompt and cutoff. Scores are the model's sigmoid of the image–text similarity. Tags are derived in the §6.5 projection with the AI origin, so changing a prompt or cutoff re-scores stored embeddings without running the image model.
- `aurora`, `green aurora`, and `red aurora` are concepts, replacing the Bonsai question plugin (§6.6).
- While the scene pack is on, an image it has embedded takes its AI tags from the vision packs and plugins only: the description model's own tags are hidden, its description and categories stay, and its tags still trigger plugins. Images not yet embedded keep the model's tags. Turning the pack on or off re-projects the embedded images; no model runs again.
- Search by meaning encodes the query text in the worker and ranks assets by similarity in memory, combined with the existing filters. No vector database is used.

**Animal pack.**

- Candidates are assets whose scene embedding reaches its cutoff on any of 53 animal trigger prompts: 0.005, or 0.0005 for the dog, cat, horse, pet, and animal prompts, which SigLIP scores low in busy scenes. The cutoffs are recall-oriented and chosen separately from the tag cutoffs on public data (COCO val2017: 76% of animal images found, 0.35% of animal-free images sent on; about 6% of the owner's library; ADR 0029). The detector runs only on them and decides. A new trigger version clears the stored flags in a migration; they are recomputed from stored embeddings without queueing detections. Storing a scene embedding records the candidate flag and, while the animal pack is on, queues the detection.
- The animal worker is `mochi-vision-worker` in animals mode, a second supervised process on the scene pack's ONNX Runtime. Results (boxes as preview fractions, top three species, tags) are stored per asset in `asset_animals`, keyed by the pack's release identity and preprocessing version.
- Boxes with confidence ≥ 0.5 are cropped (10% margin), squashed to 224×224, embedded with BioCLIP 2, and classified by softmax against the species table: 79,485 animal species, excluding taxa too small to photograph (`species-v1`, ADR 0029).
- A species with probability ≥ 0.5 is tagged by its common name. Each broader group from genus to class whose summed probability is ≥ 0.5 adds its plain name from a curated list ("deer", "songbird", "bird"), so an uncertain crop still gets the broader names (`mochi-core::animals`). Tags use regional common names.
- A species curation built into Mochi (`species-curation-v1.json`) is applied when the table loads, leaving the published files unchanged: it removes fossil and synonym rows, adds the probability of wild relatives BioCLIP confuses with domestic animals (banteng, mouflon) to the domestic species, and fixes missing or regional names. A curation change bumps the animal result version, so **Run on existing images** re-runs earlier results.
- A **place** on a folder or group selects the prior. A captive place's species list boosts its species without excluding others; a wild place applies a regional range filter.

**Scheduling.** Pack jobs are cheap, so the scene pack does not follow the source's analysis mode: while it is installed and on, each new preview queues its embedding. **Analyze** (`analyze_assets`, §7.4) queues every installed pack for the chosen images, so it works with the scene pack alone; the AI model joins only when it is set up. The animal pack is triggered by scene results. Enabling a pack asks before queueing existing images, showing the count and an estimate from the measured local rate. Pack jobs pause and cancel with AI analysis and run on their own worker, whose CPU threads come from the background budget (ADR 0028).

**Release gates.** A pack is offered on a platform only after:

1. A native ONNX Runtime smoke test and measured throughput on that platform, starting with Windows x64.
2. Labelled quality sets that fix the concept and species cutoffs: owner-labelled for the scene concepts and aurora; public labelled datasets (COCO val2017) for the animal pack, whose cutoffs must hold for any library rather than fit the owner's.
3. A licence review of every model and table. In particular, the detector is MegaDetector v6 `MDV6-apa-rtdetr-c` (Apache-2.0, replacing v5's AGPL-3.0 YOLOv5 lineage; ADR 0029), and the BioCLIP 2 species table comes from TreeOfLife-200M (CC0 as a compilation; the pack uses its taxonomy, common names, and text embeddings, not its images, which carry mixed licences).

On 2026-11-29 the owner chose to show both packs in Settings, with gate 2 met for the animal pack on public data. The licence review passed on 2026-11-30 (ADR 0029); it found that the species table's common names are CC-BY-4.0 (GBIF Backbone Taxonomy) and need attribution.

## 7. Persistent jobs and user interface

### 7.1 Job pipeline

Persist these job types:

- Source reconciliation.
- Full-file hashing.
- Metadata/XMP import.
- Preview generation.
- Preview conversion (JPEG to WebP, ADR 0011).
- AI analysis.
- Analysis plugin questions (§6.6).
- Image embedding and animal identification (§6.7).
- Search projection.
- XMP write-back.
- Cache relocation.
- Artifact download/update.

Persist jobs before execution. Use bounded Tokio channels while SQLite remains authoritative. Recover expired running leases after crashes, propagate cancellation, and retry transient failures up to three times with exponential backoff.

Within each asset, hashing and XMP import precede preview and inference so duplicate content is collapsed before expensive work. The MVP processes only while Mochi is running; it does not install a service or login agent.

### 7.2 Operations

- Enforce a single running Mochi instance per user.
- Keep two automatic local snapshots of the SQLite database next to it using `VACUUM INTO`. Snapshots never leave the local disk.
- Removing a source removes its locations. Assets still referenced by other locations are kept. The user chooses, in a confirmation that lists the affected, analyzed, edited, and grouped images, what happens to assets left without any location: **Keep as orphaned files** (the default) retains them as orphans (§1.1); **Delete the folder index** purges them with their previews, analyses, edits, and group memberships. Queued jobs for the source and purged assets are cancelled. Originals and sidecars are never touched (ADR 0010).
- The user can export the whole library database from Settings as a `VACUUM INTO` snapshot written beside the chosen file and renamed into place, never inside the data folder. It contains folder paths and file names, so it is shown as private.
- No crash reporting or telemetry in the MVP. Logs stay local, and users can export a sanitized diagnostic bundle manually.

### 7.3 UI

Navigation is a sidebar with Library, Processed (TIFF exports, newest capture first, ADR 0034), On this day (ADR 0038), Groups, Sequences, Duplicates (only while duplicate copies exist), Folders, and Activity; **Settings** is pinned at the bottom. The UI offers System, Light, and Dark themes; the choice is stored in `settings` and every color comes from theme tokens with WCAG AA contrast in both themes (ADR 0008). The sidebar, filter pane, and detail pane are resizable, the sidebar collapses to an icon rail, and the Library has a thumbnail size control; these per-machine layout preferences live in WebView storage (ADR 0014).

Dashboard:

- Unique images.
- File copies and duplicate copies.
- Processed and unprocessed images.
- Failed and offline images.
- Hashing, preview, inference, and download progress.
- Queue depth and processing rate.
- Active model and backend.

Library:

- Virtualized thumbnail grid, newest capture first (ADR 0041).
- Full-text search across description, tags, categories, filename, and folder. With the scene pack enabled, a **Search by meaning** option ranks images by the query's similarity (§6.7).
- Source, folder, status, category, and tag filters.
- Dynamic facets built from the indexed data, grouped as Date (capture year and month, camera clock), Camera (model, lens), Exposure (ISO, aperture, focal-length buckets), Tags, and Categories. Values are OR-ed within a facet and AND-ed across facets; each count reflects all active filters, including the facet's own selection, and values with no matches are hidden unless selected. Active filters show as removable chips (ADR 0008). Counts are served from a disposable in-memory projection rebuilt from SQLite, and the panel dims while counts for a new selection are pending (ADR 0013).
- A checkbox on each tile for multi-selection, with **Create group** and **Add to group** in the selection bar. Dragging a rectangle across the grid selects the tiles it touches; Shift adds them to the current selection (ADR 0041).
- Multi-selection with an **Analyze** action and a folder tree with **Analyze folder**.
- A right-click menu on each tile, also opened with the menu key, offers **Open details** and **Analyze image**. On a tile inside a multi-photo selection it offers **Analyze N selected images** instead. Where the group buttons would be offered, it also offers **Open in Lightroom Classic** and **Open in LightCraft** (**Open N images in …** for a selection), which hand the images to the editor by reference into its **Opened from Mochi** collection or album (ADR 0035). Where installed, **Open in Photoshop** and **Open in PhotoCraft** open up to 20 originals in place (ADR 0039). The On this day thumbnails and grid offer the same menu without selection.
- **Select all matching** extends a selection to the current search and filters without loading every ID into the UI.
- Bulk action bar: **Add tags**, **Remove tags** (lists tags in the selection with counts), **Set categories**, **Analyze missing**, **Re-analyze**, **Clear description overrides**, and **Undo last bulk edit**. Every bulk action shows affected images and, when write-back applies, affected sidecars before confirmation.
- Filters for edited by me, unanalyzed, older-model analysis, has hidden tags, and tag origin.
- **Show orphaned files** includes orphaned assets (§1.1), badged as orphaned; it is off by default and part of the filter state, so **Clear all** turns it off.
- The applied filter survives navigation between views; **Clear all** clears it everywhere, so returning to the Library after clearing shows the unfiltered library.
- Detail panel, editable in place with one command per change and no Save button:
  - Description with an `AI` or `Edited` badge and **Revert to AI**.
  - Tag chips with origin badges (`AI`, `You`, `Lightroom`, `Kept by Lightroom`). Removing a chip drops an AI tag, hides a Lightroom keyword locally, or deletes a user tag. An add field autocompletes from the vocabulary. **Show hidden** lists removed and hidden tags with **Restore**.
  - Category toggle chips from the controlled list, 1–3.
  - Analysis model, prompt version, date, older-model flag, and **Re-analyze**.
  - RAW metadata, locations, availability, per-location XMP state, and errors.
- Duplicate-locations panel with show-in-folder actions.

Tags screen:

- Searchable table of every keyword with origin, image count, and active rules.
- **Rename** and **Merge** for Mochi tags, **Block** for AI tags, **Hide** for Lightroom keywords, and **Remove rule**.
- `preview_rule_impact` shows affected images and sidecars before confirmation; recompute progress is shown while a rule applies.

Groups screen (ADR 0008):

- User-created collections of logical assets, created from a Library selection with a name and manual tags.
- Each group shows its manual tags and **inherited tags**: the deduplicated union of its members' effective tags, excluding hidden tags and tags already set manually, with member counts. Group tags stay on the group; they never enter image tags, search documents, or XMP.
- Rename, edit tags, remove members, delete, **Analyze group**, **Show in Library**, and, where Lightroom Classic runs (natively, or under Wine once set up on Linux), **Open in Lightroom Classic** (ADR 0030), and, where LightCraft is installed, **Open in LightCraft** (ADR 0033). A toast counts members left out because their folders are offline or their files are gone.

Duplicates screen (ADR 0020):

- Logical images with more than one retained location, each with every copy's library folder, relative path, availability, and whether it is a hard link. A summary gives duplicated images, extra copies, and the disk space they take; hard links take none.
- Read-only: Mochi never deletes or moves a file. The user removes copies in the file manager and rescans.

On this day screen (ADR 0038):

- RAW images taken on one calendar day in every year, newest year first, each year as a strip of thumbnails with **Show all** opening that year in the grid.
- The day defaults to today; a picker offers any day of the current month. The day is read from the capture time in local time.

Sequences screen (ADR 0019):

- Interval sequences such as timelapses, derived on each request from capture metadata. A sequence is at least 20 frames from one camera, lens, and focal length, taken at a steady interval that may drift gradually. Short pauses between matching runs are bridged. Nothing is stored and no file is changed.
- Each card shows a cover frame, the start time, frame count, interval, duration, camera, and exposure range. Opening a sequence shows its frames in capture order with the detail panel, plus **Create group** to keep, tag, or analyze it as a group.

Activity screen (formerly Processing): the current analysis image with backend, rate, and ETA; **Pause**, **Resume**, and **Stop** for analysis; running, queued, failed, and recent jobs with kind, target file, library folder, origin, attempts, time running or last update, creation time, job ID, and last error; and analysis and bulk-edit batches with scope, progress, and cancel.

Settings screen:

- Appearance: System, Light, or Dark. On Windows the accent follows the system accent color whenever a shade keeps AA contrast (ADR 0017).
- AI model: model profiles with verification and install state; only verified profiles can be activated (§6.3). **Download and set up** fetches the pinned model and the runtimes this computer can use after the user approves the listed files, sizes, sources, and destination (ADR 0009); files the user already has can be set up from a folder instead.
- Analysis plugins: each plugin with an on/off switch, what it tags, how many images have results, and **Run on analyzed images** (§6.6).
- AI packs: each pack with what it adds, download size, install state, on/off switch, how many images have results, **Run on existing images**, and **Remove**. The animal pack is unavailable until the scene pack is installed (§6.7).
- Places: create captive or wild places, edit a captive place's species list, and assign places to folders and groups (§6.7).
- Processing hardware: detected CPU, memory, and GPU, each backend's availability or disabled reason, measured or reference rate, quality note, and a recommendation computed in Rust. Changing the backend never re-queues work.
- Storage: the cache, AI models, and data folders with **Change** and **Use default** for the first two, a review of each move (size, free space, warnings, and whether to remove the old copies), and move progress with cancel (§5.2).
- Lightroom Classic: the Mochi plug-in's state, with **Install plug-in**, **Update plug-in**, and **Remove** (ADR 0030). On Linux, where Lightroom can only run under Wine, the section first offers a Lightroom shortcut found in the application menus or asks for the Wine folder, and **Stop using…** forgets it.
- Library data: **Export library** (§7.2) and **Import library**, which replaces this library with an export after a backup, at the next start, re-encoding paths from another system and making previews again (ADR 0036).

Folders screen: each source with **Quick rescan**, **Rescan**, and **Remove**; removal asks what happens to its index (§7.2). An offline source shows why ("Disk not connected" with the disk label, or "Folder not found") and offers **Locate folder…** instead of **Rescan**, plus **Re-attach** when its disk was found under another drive letter (ADR 0015). The Library shows a notice while any folder is offline. A notice links to orphaned images kept from removed folders.

Lightroom/XMP settings per source:

- Import status.
- Write-back enabled or disabled.
- Pending exports.
- Conflicts and errors.
- Last synchronization time.
- Restore previous sidecar action.

### 7.4 User-scoped AI analysis

AI inference is expensive (CPU rates are tens of images per hour), so the user decides which photos are analyzed.

- Each source has an AI analysis mode. New sources default to `manual`: indexing, previews, XMP import, and search run, but no analysis job is created. In `automatic` mode, every newly hashed asset in the source is queued for analysis once its preview exists.
- `analyze_assets(scope)` also queues the installed vision packs for the scope (§6.7) and fails only when neither the AI model nor a pack is set up. It accepts a scope of selected asset IDs, a source folder (source ID plus relative folder path key, recursive), a whole source, or every unprocessed asset. Rust resolves the scope to logical assets in SQLite and persists one analysis job per asset for the active model and prompt; the frontend never enumerates files.
- Before a run, show the number of assets that still need analysis for the active model, already-analyzed assets that will be skipped, and an estimated duration from the measured local rate for the active backend.
- A scope request is idempotent. Analyses are keyed by content hash, model identity, and prompt version, so requesting an asset twice, or requesting a duplicate whose other copy is already analyzed, creates no second analysis. Assets without a preview get one first.
- Analysis selects logical assets, not locations: analyzing a folder analyzes each image in it once, and any copies in other folders or sources show the same result.
- `cancel_analysis(scope)` cancels queued analysis jobs for the scope; the running image finishes or is interrupted, and completed analyses are kept.
- `pause_analysis` and `resume_analysis` affect only AI analysis: while paused the inference worker claims no new job, the running image finishes, and scanning, hashing, previews, and projection continue. The paused state is persisted and survives restart.
- Scopes also accept a group.
- Switching a source from `manual` to `automatic` asks whether to queue its existing unanalyzed images or only new ones. Each analysis job records its origin (`automatic` or `user`). Switching to `manual` cancels queued `automatic` jobs for its assets unless another automatic source also contains them; `user` jobs are kept.
- Model changes still never trigger reprocessing; `reprocess_existing` stays explicit and accepts the same scopes. Re-analysis with the same model and prompt replaces the stored result for that key; with a different model it adds a new current analysis. User edits survive both (§6.5).
- Scopes also accept the current search and filters, frozen when the request is made.
- User-requested analysis runs ahead of `automatic` jobs on the single inference worker.
- Analysis needs only the preview: an offline asset with a cached preview is analyzed. One without a preview is skipped with the reason "offline, no preview" and is queued again when a location reconnects.
- `list_analysis_batches` reports each request's scope, progress, and state. Cancelled items are marked cancelled, not failed.

## 8. Packaging and updates

Use Tauri's platform bundling:

- Windows: signed per-user NSIS installer using system WebView2.
- macOS: signed, hardened, notarized Apple Silicon application distributed in a DMG.
- Linux: AppImage built on the oldest supported glibc/WebKitGTK base image.

Build each target on a native CI runner. Include LibRaw and the preview worker but download model and inference artifacts only after explicit consent. Generate SBOMs and third-party notices.

Mochi is licensed under AGPL-3.0-only and uses LibRaw under LGPL-2.1 (ADR 0044, superseding ADR 0040). Each installer ships `LICENSE`, `NOTICE`, LibRaw's licence and copyright files, and the licence texts of bundled crates and npm packages generated from the lockfiles.

Keep application updates separate from model/runtime updates.

## 9. Test and acceptance plan

### 9.1 Automated and fixture testing

- Unit-test fingerprints, invalidation, cache rules, taxonomy validation, retries, and artifact verification.
- Property-test path normalization and job-state transitions.
- Test full BLAKE3 hashing across renames, copies, hard links, timestamp changes, interrupted reads, and files modified during hashing.
- Verify network scans never trust path, size, and modification time as a content identity; verify overlapping source roots are rejected.
- Verify a metadata-only DNG byte change creates a new content asset but reuses the prior analysis only when the same location's generated preview is byte-identical; changed previews and unrelated locations do not qualify.
- Verify byte-identical files create one logical asset and reuse preview/analysis.
- Verify different content with matching filename, size, or capture time remains separate.
- Integration-test SQLite migrations, FTS synchronization, writer serialization, pagination, and crash recovery.
- Maintain a licensed RAW corpus covering supported formats, orientations, missing previews, bitmap previews, unusual color profiles, and corruption.
- Maintain XMP fixtures containing flat and hierarchical keywords, namespaces, develop settings, ratings, Unicode, malformed XML, and concurrent changes.
- Verify additive XMP write-back preserves every pre-existing semantic property.
- Test sidecar atomic replacement, conflict refusal, backup, and restoration.
- Test sidecar creation races, replacement failure, and competing edits before and after the final recheck on each native platform. Disable write-back wherever no-lost-update behavior cannot be demonstrated.
- Test model timeouts, crashes, malformed JSON, missing vision support, wrong projectors, and backend fallback.
- Property-test the §6.5 projection: layer precedence across all origins, `map` chains and cycle rejection, `map` never touching Lightroom keywords, `hide` never touching Mochi tags, and applying then deleting a rule restoring the prior projection.
- Verify re-analysis with the same and a different model preserves every user edit; per-image edits update projection and FTS in one transaction; rule recompute jobs are idempotent and crash-resumable; bulk undo restores exact prior rows; frozen scopes exclude later arrivals; duplicates share edits.
- Unit-test the XMP sync diff: add and remove sets, externally removed, externally re-added handover, and the flat-value guard (Lightroom `dog` next to Mochi `dog`). Simulate Lightroom restoring a removed entry across several sync cycles and verify the sidecar converges.
- Verify rapid per-image edits coalesce into one sidecar write, and a conflict during a bulk write refuses only that location.
- Component-test origin badges, per-origin removal, **Show hidden**/**Restore**, and confirmation counts; add a packaged-app Playwright flow for edit, re-analyze, rename, search, sidecar update, and bulk undo.
- Run end-to-end tests for add source, hash, deduplicate, preview, analyze, search, restart, disconnect, and reconnect.
- Hash originals before and after processing to prove Mochi never modifies them.
- Performance-test 100,000 logical assets, virtualized scrolling, and representative FTS/filter queries under 200 ms.
- Test Windows WebView2, macOS WKWebView, and Linux WebKitGTK separately.

### 9.2 Acceptance criteria

- Renaming or copying a RAW never causes a second preview or AI analysis after its full hash is known.
- Two byte-identical files appear as one image with two locations.
- Statistics distinguish unique images from file copies.
- Lightroom-exported XMP keywords become searchable in Mochi.
- Opt-in write-back adds Mochi keywords without removing or changing existing Lightroom metadata.
- Manual edits survive every re-analysis.
- Renaming or merging a tag updates search and Mochi-owned sidecar entries and never changes Lightroom keywords.
- An entry restored by Lightroom never causes a write loop.
- XMP write-back is enabled on a platform only after native tests demonstrate no lost Lightroom edits across the read, merge, and replacement window. Otherwise that platform remains import-only.
- Originals remain byte-identical after every Mochi operation.
- A stopped or crashed application resumes without repeating valid completed work.
- The shared core contains no Windows-only filesystem, process, path, or credential assumptions.
- The same application/core code compiles for `win-x64`, `osx-arm64`, and `linux-x64`; only adapters and packaging differ.

### 9.3 Delivery order

1. **Bonsai feasibility:** freeze artifacts, corpus, and rubric; generate candidate hardware/backend rows; run native Windows CPU and CUDA probes; record per-row throughput, quality, and the default-model decision in an ADR. Do not start the full UI or end-to-end processing pipeline before this gate passes.
2. **Core library:** add only the Rust crates needed for content identity, serialized SQLite writes, source reconciliation, persistent jobs, and their tests. This independent work may proceed while the inference gate runs.
3. **Preview and XMP:** validate the LibRaw worker against the RAW corpus; implement XMP import. Enable write-back per platform only after its separate no-lost-update gate passes.
4. **Application integration:** supervise the verified inference sidecar, connect the processing pipeline, add narrow Tauri commands and the UI, and test restart and duplicate reuse end to end.
5. **Native release gates:** package and smoke-test each supported OS/backend on its native runner before claiming support. Apple Silicon Metal compatibility is required before macOS release.
6. **Vision packs:** pass the §6.7 gates (native ONNX Runtime CPU on Windows first, labelled cutoffs, licence review) before building the vision worker, the pack jobs, and their UI. The scene pack comes before the animal pack, which depends on it.

## 10. Major risks and exclusions

### Major risks

- **Initial hashing cost:** complete content hashing is I/O intensive. Bound work per volume, expose byte progress, support pause/resume, and reuse verified hashes.
- **Duplicate XMP differences:** identical RAW copies may have different sidecars. Preserve per-location provenance and expose their union at the logical image level.
- **Catalog-only Lightroom keywords:** these remain invisible until Lightroom exports XMP. Explain the required Lightroom setting in onboarding.
- **DNG write-back:** writing Lightroom-compatible DNG keywords would modify the original, so it remains unsupported.
- **Extensible XMP:** refuse write-back whenever existing XML cannot be preserved safely.
- **Bonsai runtime maturity:** make multimodal CPU/CUDA feasibility a release gate.
- **Webview differences:** avoid browser-edge APIs and test all supported platform webviews.
- **LibRaw FFI:** isolate all unsafe/native behavior in the preview worker.
- **macOS security:** validate notarization and hardened-runtime behavior for downloaded sidecars before macOS release.
- **Linux fragmentation:** publish a supported distribution/backend matrix and retain CPU fallback.
- **Vision model licences:** the animal detector's weight licence (Apache-2.0 per the model zoo, CC-BY-4.0 on its Zenodo record) and the species table's mixed-licence sources must clear review, or be replaced, before the animal pack ships (§6.7).
- **Second runtime:** ONNX Runtime adds a native library and worker process to package, sign, and supervise on every platform.

### Explicit MVP exclusions

- Direct `.lrcat` database access.
- Lightroom Cloud APIs.
- Embedded DNG/JPEG/TIFF metadata writes.
- Destructive two-way keyword deletion. Mochi removes only entries it wrote (§4.2) and never deletes Lightroom keywords.
- Lightroom ratings, flags, and color-label synchronization.
- A vector database. Search by meaning uses the scene pack's embeddings in SQLite (§6.7).
- Face recognition.
- Training models on the user's labels.
- Visually similar duplicate detection.
- RAW editing or XMP develop-setting changes.
- Cloud inference.
- JPEG and HEIC indexing. (TIFF is indexed as processed images, ADR 0034.)
- Mochi-generated alternative model profiles.
- Processing after Mochi exits.
- Intel macOS, Windows ARM64, and Linux ARM64.
- Sandboxed Flatpak or app-store distribution.
