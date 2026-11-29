# Implementation status

Last updated: 2026-09-25, branch `docs/plan-review`.

This file summarizes progress against the delivery order in `docs/implementation-plan.md` §9.3. The plan remains the specification. Design discoveries are recorded in `docs/decisions/`.

## Current update

Since the snapshot below, migration 0008 and Rust services for immutable analyses, user edits, vocabulary rules, and resumable search projection were added. `mochi-inference` now provides the v3 analysis contract, verified artifact setup, and a supervised `llama-server` service with CPU fallback. Windows child containment uses a Job Object. These services are not yet connected to Tauri commands or the job pipeline.

TIFF exports are now indexed as processed images in their own **Processed** section, ordered by capture time, newest first (ADR 0034, migration 0020). The preview worker decodes them without LibRaw. No owner TIFF corpus has been run yet.

A tile's right-click menu can now open the image, or the selection, in Lightroom Classic or LightCraft, into an **Opened from Mochi** collection or album (ADR 0035). Not yet tried against a live editor.

**Import library** in Settings replaces the library with an export, re-encoding its paths when it comes from another system, and **Quick rescan** in Folders reuses hashes by path, size, and modification time on any disk (ADR 0036). Not yet tried by moving the owner's library to another computer.

Folders on disconnected disks are now detected at startup and every 5 seconds. They are shown as offline, their hashing waits, and they can be re-attached after a drive-letter change or located by hand (ADR 0015).

Qwen3-VL 2B replaces Bonsai 27B as the default photo model (ADR 0037): about 15 times faster on CPU and 7 times on CUDA, with a third of the download. Qwen3-VL 4B and Bonsai stay selectable in Settings, each with its own **Download…**, and all run on the same pinned runtime. Measured on Linux only; existing Bonsai setups are not switched.

Mochi is not complete. Remaining work includes app-level inference and user-scoped analysis, editing and search commands and UI, XMP import integration and safe opt-in write-back, cache limits, native platform containment, packaged end-to-end tests, and certified support rows. The detailed inventory and verification results below describe the earlier 2026-09-24 snapshot; read this update for later changes.

## Delivery order

| Step | State |
|---|---|
| 1. Bonsai feasibility gate | **Closed by owner decision** (ADR 0004). CUDA passed the technical run and quality review, with prompt v3 frozen as the default. CPU passed the technical run and is a quality-unverified fallback. Package smoke tests remain before certification. |
| 2. Core library | **Mostly done.** See below. |
| 3. Preview and XMP | **In progress.** Read-only XMP import is implemented and tested. The LibRaw preview worker, its process supervisor, the preview cache and the `preview_generation` job are implemented. The full pipeline produced 181 previews for 182 owner RAW/DNG files under WSL, with originals verified unchanged; the one failure is a JPEG XL DNG. Remaining: OS memory limits and Job Object cleanup, cache eviction, and a native Windows build. |
| 4. Application integration | **In progress.** The Tauri 2 shell and React UI (Library grid, detail panel, Folders, Activity) run on scan, hash and preview data. A per-user NSIS installer builds natively on Windows. Search, XMP keywords in the UI, AI inference and the analysis-scope controls remain. |
| 5. Native release gates | Not started. |

The owner closed the feasibility gate on 2026-09-24. CUDA is the default backend. CPU is a labeled, quality-unverified fallback. The UI and inference integration may proceed.

## Feasibility gate (step 1)

- `scripts/feasibility_gate.py` sends a JPEG and a structured-output schema to `llama-server`, normalizes and deduplicates tags, and retries malformed output once. It verifies artifact SHA-256 values and every extracted runtime executable/DLL before launch. CUDA runs must show real GPU and vision-projector offload. The report includes nearest-rank p95 timings.
- `scripts/prepare_feasibility_corpus.py` selects an even, orientation-filtered corpus.
- `scripts/review_feasibility_gate.py` creates a local-only owner scorecard and validates the quality rubric.
- Instructions are in `docs/feasibility-gate.md`.
- **Windows CUDA technical result:** 50/50 owner-provided RAW previews yielded valid normalized structured output, with 65/65 model layers and the vision projector on CUDA. Median 5.101 s, p95 5.499 s, sustained 699.47 images/hour on this one RTX 5060 Ti configuration. The frozen private corpus manifest and technical report have SHA-256 digests recorded in ADR 0004. This is not a general support claim.
- **Still needed:** owner-review CPU descriptions/tags/hallucinations (CUDA done, uniform method), measure RAW preview generation separately, and record the default-model decision. Native package and end-to-end smoke tests are required before any row becomes certified. WSL results are diagnostic only.

## Core library (step 2)

Crates in the workspace:

| Crate | Contents |
|---|---|
| `mochi-app` | Library-only composition, with no Tauri yet. `SourceService` adds sources after canonicalizing the root and rejects overlapping roots atomically in the writer, then schedules the scan. `ScanJobHandler` handles `source_reconciliation` jobs and `HashJobHandler` handles `full_file_hashing` jobs, with a per-volume `HashLimiter` and a cached filesystem-trust decision. `indexing_runner` wires both pools. `ProcessPreviewGenerator` supervises up to two worker processes, killing and replacing any that time out, crash or break protocol. `PreviewJobHandler` tries each online copy, installs verified outputs, and records previews, RAW metadata and permanent failures. `register_previews` adds the preview pool. End-to-end tests cover add, scan, hash, dedupe, rename, overlap rejection and restart. |
| `mochi-cache` | Content-addressed preview and thumbnail layout, temporary outputs inside the cache root, SHA-256-verified atomic installation, and a startup sweep of stale temporary files. |
| `mochi-preview-worker` | Isolated LibRaw 0.22.2 executable (git submodule, compiled by `build.rs`) that speaks newline-delimited JSON on stdin/stdout. It picks the largest embedded preview or falls back to a half-size demosaic, applies orientation, and writes a 1536 px preview and a 320 px thumbnail at JPEG q85 with SHA-256. This is the workspace's only `unsafe` code. See ADR 0006. |
| `mochi-core` | Platform-neutral contracts. `ContentHash` (BLAKE3) and `JobKind`. `PathKey`, `CacheRelativePath` and `PlatformPaths`. `FileIdentity`, `FileLocatorFingerprint` and `FileIdentityProvider`. `EntryClassifier`, `PathCodec`, `LocationRepository`, `HashedLocation` and `ScanSummary`. `JobClaim`, `JobState` and an async `JobRepository`. The RAW/DNG and processed (TIFF) extension policy, `MediaKind` (ADR 0034). The preview worker protocol (`mochi_core::preview`), with hex `PathKey` serialization. |
| `mochi-indexer` | `StreamingContentHasher`, which discards hashes of files that change mid-read. A source walker that never follows links and skips cloud placeholders. `reconcile_source`, which reuses verified hashes and otherwise queues hashing jobs, and marks files missing only after a complete scan. The `hash_location` job handler. `HashLimiter` (two streams globally, one per volume). |
| `mochi-db` | Forward-only migrations 0001–0007 covering sources, assets, locations, the hash cache, jobs, FTS5 search, capability probes, job errors, the browse index, previews and RAW metadata. Registering a hash queues its preview job in the same transaction. Asset/location registration with orphan tracking. Scan generations, the missing and offline states, and library counts. A leased job queue: per-kind FIFO claims, a retry backoff of 1/2/4 seconds, release, cancellation and crash recovery. The search projection. `DatabaseWriter`, the single serialized writer thread. Source listing and atomic overlap-checked source insertion. Coalesced source-scan jobs. A bounded read-only pool and keyset library browse. |
| `mochi-jobs` | A Tokio job runner. Each kind gets a bounded worker pool. Leases are renewed on a heartbeat. Handlers are interrupted on cancellation or shutdown. Transient failures are retried, and expired leases are recovered at startup and periodically. |
| `mochi-platform` | Application directories per OS. Lossless path keys and source-root overlap detection. Trusted file identity (local filesystems on the root's volume only) and a volume key. Classification of links and cloud placeholders. Capability detection for OS, CPU, RAM and NVIDIA GPUs. Supported-configuration row matching and verification of the minisign-signed support manifest. |
| `mochi-xmp` | Unverified read-only Lightroom/darktable sidecar and DNG-embedded keyword import, with per-source provenance and conservative malformed-packet salvage. No write-back implementation exists. |

Relevant ADRs:

- `0001-supported-configurations.md`: the signed support matrix and probe policy.
- `0002-path-keys-and-file-identity.md`: path encoding, which filesystems are trusted, reconciliation and scanning.
- `0003-job-runner-and-writer-actor.md`: the writer thread, queue contract and runner.
- `0005-user-scoped-analysis.md`: the user chooses which photos and folders are analyzed.
- `0006-libraw-preview-worker.md`: LibRaw build, FFI boundary, worker protocol and known gaps.

### Remaining core work

- Verify the new read-connection pool and keyset-paginated library browsing against the 100,000-image performance target.
- Progress reporting in files and bytes.
- `location_keywords`, `xmp_states`, `previews`, `analyses` and other tables are added when their milestones need them.

## Verification

Native Windows on 2026-09-24 (MSVC 14.44, Windows SDK 10.0.26100, Rust 1.98.1):

- `scripts/test-windows.ps1`: clippy with `-D warnings` and 207 workspace tests pass. This includes LibRaw, zlib and SQLite compiled with MSVC and `winapi-util` file identity. Two Windows differences were fixed: directories cannot be opened as files, and `SystemTime` has 100 ns resolution.
- `scripts/build-windows-installer.sh`: builds `Mochi_0.1.0_x64-setup.exe` (3.6 MB, unsigned, per-user NSIS, bundling `mochi-preview-worker.exe`). Manual install and smoke testing is pending.


Last full run under WSL (Linux, ext4 temporary directories) on 2026-09-24, after the native CPU benchmark finished:

- `cargo fmt --all -- --check`: passes.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: passes.
- `cargo test --workspace --all-features`: 200 tests pass. This includes the read pool, keyset browse, search, `mochi-xmp`, the `mochi-app` end-to-end indexing tests and the preview worker. It also fixed a read-pool bug: the migration-version check failed to prepare on a database that had never been migrated.
- `MOCHI_RAW_SAMPLES=<six owner RAWs> cargo test -p mochi-preview-worker --release`: passes, covering both the embedded and the half-size demosaic paths.
- `python3 -m unittest discover -s scripts/tests`: 17 tests pass.
- `MOCHI_RAW_LIBRARY=<owner folder> cargo test --release -p mochi-app --test previews real_library`: passes on both approved folders (182 assets, 181 previews, 1 JPEG XL DNG unsupported, originals rehashed unchanged).
- Earlier: `cargo clippy --target x86_64-pc-windows-msvc` passes for `mochi-core`, `mochi-platform` and the `mochi-jobs` library. Crates with C/C++ dependencies (SQLite, BLAKE3, LibRaw) need MSVC.

Not verified:

- No native Windows or macOS build or test run of the Rust workspace. That includes the LibRaw MSVC build, wide-path handling, `winapi-util` file identity, placeholder attributes and `SF_DATALESS` detection.
- The read pool and browse queries have not been measured at the 100,000-image scale.
- No platform or backend is claimed as supported. No support-matrix row is certified.

## Known limitations and open questions

- **Placeholder directories make a scan incomplete.** No file in that source is marked missing until the directory is local. If OneDrive marks online-only folders this way, deleted files in such a source are never reconciled. This needs a check on native Windows.
- **Evicted cloud files stay `online`.** A previously indexed file that became a placeholder is kept retained rather than marked missing.
- **Linux bind mounts are not detected as overlapping roots.** A file reached through one is counted as a duplicate copy.
- **ReFS is untrusted.** Files on ReFS are always fully hashed until 128-bit file IDs are read.
- **Migration 0001 was edited before any release.** `modified_at TEXT` became `modified_ns INTEGER` and `file_identity` was added. Every later change uses new migrations.
- **XMP directory enumeration is not yet batched.** Importing many RAWs from one folder currently rescans it for each location; the indexing pipeline must reuse one directory inventory before large-library benchmarks.
- **XMP open remains race-sensitive.** A sidecar swapped after the no-follow classification may be opened through a link. The platform adapter needs a no-follow, regular-file opener before untrusted-source release.
- **Native XMP filename matching is not yet wired.** The importer requires a platform-supplied directory-aware matcher, but the native case-sensitivity probe is still missing.

## Suggested next steps

1. Have the owner review the CPU 50-image responses. Keep release support rows uncertified until native package and end-to-end tests pass.
2. `ProcessSupervisor` in `mochi-platform`: Windows Job Object / Unix process group, with memory limits for preview workers and later `llama-server`. Then cache eviction and the size budget.
3. Build and test the workspace natively on Windows (MSVC), including LibRaw and the non-ASCII path test.
4. Wire XMP import into the indexing pipeline with one directory inventory per folder, a native case-sensitivity probe and a no-follow opener.
5. Measure indexed browse and search latency at the 100,000-image scale.
