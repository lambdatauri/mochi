# ADR 0006: LibRaw preview worker

Status: accepted. Worker, supervisor and cache are implemented and tested under WSL. Native Windows and macOS builds are not done yet.

## Decision

- **LibRaw source.** LibRaw 0.22.2 (commit `b93f6e45c194f5df9b02a43b1af9a54b4f41f33f`) is a git submodule at `mochi-preview-worker/libraw`. `build.rs` compiles exactly the `LIB_OBJECTS` list from LibRaw's `Makefile.dist` with the `cc` crate, always at `-O2`. No system LibRaw, no bindgen, no network access during the build. Bumping LibRaw means moving the submodule and changing `PREVIEW_GENERATOR_VERSION`.
- **FFI boundary.** A small C++ shim (`shim/mochi_libraw.cpp`) exposes eight C functions: create and free a handle, open, metadata, largest embedded preview, half-size demosaic, free an image, and error text. Every shim entry point catches C++ exceptions. `src/ffi.rs` is the workspace's only module with `unsafe`; the crate root denies `unsafe_code`.
- **Worker protocol.** One JSON request and one response per line on stdin/stdout. The types live in `mochi_core::preview`, so the supervisor never links LibRaw. Paths travel as hex-encoded `PathKey`s, so non-UTF-8 Unix paths and unpaired UTF-16 Windows paths survive the trip. Requests longer than 64 KiB or not valid JSON get an `invalid_request` response, and the worker keeps serving. Failure messages never contain paths.
- **Pipeline.** Following plan §5.1: take the largest JPEG or bitmap embedded preview and apply the LibRaw orientation code (`tflip` of the chosen preview, otherwise `sizes.flip`). If the preview is missing, unreadable or under 1024 px on its long edge, fall back to a half-size demosaic with camera white balance, sRGB, 8-bit, oriented by LibRaw. Then Lanczos3 down to at most 1536 px (preview) and 320 px (thumbnail), JPEG quality 85, and SHA-256 of each output.
- **Outputs.** The worker creates only the two temporary paths the supervisor names, with `create_new`. If a write fails, it removes only files it created itself. Verification, the atomic move into the cache and flushing the directory are the supervisor's job.
- **Limits.** LibRaw's `max_raw_memory_mb` is 2048, and embedded JPEG decoding is capped at 512 MiB and 20,000 px per edge. Per-file timeouts, OS memory limits and restart after a crash belong to the supervisor, which kills the worker process.
- **Licensing.** LibRaw is dual-licensed LGPL-2.1 / CDDL-1.0. It is linked statically into the separate worker executable. The project owner must confirm which LibRaw licence Mochi distributes under (CDDL fits static linking) before the first release, and the third-party notices must include it.

## Supervisor and cache

- **Supervisor.** `ProcessPreviewGenerator` in `mochi-app` implements `mochi_core::preview::PreviewGenerator`. It keeps at most two worker processes and reuses healthy ones. A worker that exceeds the per-file time limit, exits, sends malformed output or answers with the wrong request ID is killed and replaced on the next request.
- **Preview job.** Registering a hashed location queues a `preview_generation` job in the same transaction, once per asset and generator version. `PreviewJobHandler`:
  - tries each online copy in turn;
  - moves to the next copy on `io` or `corrupt` failures;
  - records `unsupported` and other permanent failures once, so the asset is not retried on every scan;
  - records worker and I/O failures only when the job has no retries left.
  - An asset whose copies are all offline completes without a record and is queued again when a copy is registered.
  - A ready preview is skipped when both cached files still match their SHA-256.
- **Cache.** `mochi-cache` stores previews at `previews/<generator>/<2 hex>/<blake3>-<length>.jpg`, with a `.thumb.jpg` beside it. The worker writes into `previews/tmp/`. Each file's length and SHA-256 are checked against the worker's report, then it is renamed into place and the directory is flushed. Leftover temporary files are removed before the preview pool starts. SQLite stores cache-relative paths and hashes (`previews`) and the RAW metadata (`asset_raw_metadata`), in migration 0007.
- **Not yet done.** OS-level memory limits and child cleanup through a Windows Job Object or a Unix process group, which is the `ProcessSupervisor` in `mochi-platform`; LRU eviction and the size budget; cache relocation.

## Evidence

Under WSL on 2026-09-24, the release worker processed all 179 CR2/ARW files in the two owner-approved corpus folders with no failures. For the 50 frozen corpus cases it used the embedded preview every time; each preview's aspect ratio matched the corpus reference preview, and the median time was 0.26 s per file. A full-pipeline opt-in test, `MOCHI_RAW_LIBRARY=<folder> cargo test --release -p mochi-app --test previews real_library`, ran on both folders. Source add, scan, BLAKE3 hashing and previews through the real worker processes gave 182 assets and 181 verified previews in 25 s and 35 s. Afterwards every original was rehashed and matched its stored BLAKE3. The one failure is a Lightroom Classic 14.5 panorama DNG whose image data, previews included (apart from a 256 px thumbnail), is JPEG XL (DNG 1.7, compression 52546), which LibRaw 0.22 cannot decode. It is reported as `unsupported`. The opt-in test `MOCHI_RAW_SAMPLES` ran six real files (one portrait) through both the embedded and the forced-demosaic paths: orientation agreed, and the originals were byte-identical afterwards.

## Known gaps

- Built with zlib (static `libz-sys`, `USE_ZLIB`) for deflate DNG, but no deflate fixture has been tested yet. Built without libjpeg, so lossy-JPEG DNG image data cannot be demosaiced, and without JPEG XL, so DNG 1.7 JXL files are `unsupported`. Lightroom Classic 14 can write these, so JXL support (libjxl, or a later LibRaw) is a likely need.
- Lightroom `Enhanced-NR` DNGs carry only a 1024 px embedded preview, which passes the 1024 px threshold, so their stored preview is 1024 px rather than 1536.
- Embedded previews are assumed to be sRGB; ICC and Adobe RGB previews are not converted.
- The corpus was filtered to orientation 1, and only one portrait file has been tested. The licensed RAW corpus must add all eight orientations, missing and bitmap previews, and corruption cases.
- A camera LibRaw does not support fails at open, before any embedded preview can be read, so the plan's "limited support from the embedded preview" option (§3.3) is not available through LibRaw. The MVP rejects those files as `unsupported`.
- The capture time is the camera's clock with no time zone.
- The native Windows MSVC and macOS builds have not been compiled. `libraw.h` enables wide (UTF-16) paths under MSVC; the non-ASCII filename test must pass on native Windows.
