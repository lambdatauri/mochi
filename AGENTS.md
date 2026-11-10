# Mochi contributor instructions

## Source of truth

Read `docs/implementation-plan.md` completely before making architectural or implementation changes. It is the approved product and technical specification. If code and the plan disagree, stop and resolve the discrepancy rather than silently changing product behavior.

The first implementation milestone is the Bonsai/`llama.cpp` feasibility gate described in the plan. Do not build the UI, inference integration, or model/runtime management until Windows CPU and CUDA multimodal inference, structured output, representative throughput, and quality have been validated. Inference-independent crates (hashing, SQLite, indexing, XMP) may proceed in parallel.

## Product invariants

- Mochi indexes photography libraries without modifying original image bytes.
- Logical images are identified by BLAKE3-256 over the complete original file. Paths, names, timestamps, and XMP sidecars are not identity.
- Byte-identical files are one logical image with multiple physical locations. Preview generation and inference run once per logical image.
- Lightroom metadata interoperability is through XMP only. Never read or write `.lrcat` databases. Opening a group in Lightroom Classic goes through Mochi's opt-in Lightroom plug-in and Adobe's SDK, adding originals by reference (ADR 0030).
- XMP write-back is opt-in per source, conflict-aware, and limited to sidecars for proprietary RAW files. It is additive for everything Mochi did not write: Mochi may remove or rename only entries recorded in its own write ledger, and never removes or renames Lightroom keywords.
- User edits to descriptions, tags, and categories are a separate layer over immutable AI analyses. Re-analysis never discards them.
- Never embed metadata into RAW, DNG, JPEG, TIFF, or PSD files.
- Preserve unknown XMP metadata. Refuse a write when safe preservation cannot be guaranteed.
- All image analysis is local. Network access is limited to user-approved application, model, and runtime downloads.
- CPU fallback must remain available even when GPU acceleration is configured.

## Architecture boundaries

- Rust owns domain logic, persistence, indexing, hashing, jobs, cache management, XMP, inference orchestration, and platform integration.
- React/TypeScript is a presentation layer. Do not duplicate domain rules in the frontend or grant it broad filesystem, shell, database, or network access.
- Communicate with the frontend through narrow, typed Tauri commands and events.
- Keep platform-specific behavior behind traits in `mochi-platform`; do not leak Windows paths or APIs into shared crates.
- Isolate LibRaw and its unsafe FFI in `mochi-preview-worker`. Avoid `unsafe` elsewhere unless an architectural change is explicitly approved and documented.
- Run `llama.cpp` as a supervised sidecar. Do not link it into the Tauri application process.
- Run the opt-in vision packs' ONNX Runtime models in the supervised `mochi-vision-worker` process, never in the Tauri application process (ADR 0029).
- SQLite is authoritative. In-memory queues and UI events are projections, not sources of truth.
- Store cache-relative paths in the database and resolve native absolute paths through `PlatformPaths`.

## Intended workspace

The approved workspace is expected to grow into:

- `mochi-app`
- `mochi-core`
- `mochi-db`
- `mochi-indexer`
- `mochi-xmp`
- `mochi-jobs`
- `mochi-cache`
- `mochi-inference`
- `mochi-platform`
- `mochi-preview-worker`
- `mochi-vision-worker`
- `ui`

Do not create all crates as empty placeholders. Add a crate when the active milestone needs it, keeping dependencies directed toward `mochi-core` rather than between infrastructure crates.

## Implementation practices

- Use stable Rust and commit `Cargo.lock`; Mochi is an application, not a reusable library.
- Use `pnpm` for the frontend and commit `pnpm-lock.yaml`.
- Keep TypeScript strict and Tauri capabilities least-privileged.
- Prefer typed errors with `thiserror` in libraries. Reserve `anyhow` for executable boundaries.
- Use structured `tracing`; never log credentials, bearer tokens, full model responses containing private metadata, or arbitrary user paths at info level.
- Use UTC for persisted timestamps and UUIDs for durable internal identifiers.
- Use embedded, forward-only SQLite migrations. Never edit an already released migration.
- Keep database writes serialized and transactional. Use keyset pagination for library browsing.
- Make background jobs idempotent, persist them before execution, and recover expired leases after crashes.
- Use bounded concurrency for hashing, preview generation, and inference. Avoid unbounded task spawning.
- Check file size and modification time before and after full hashing; discard hashes calculated while a file changes.
- Perform filesystem replacement atomically where supported. Never delete the previous XMP state before a verified replacement and backup exist.
- Pin model/runtime artifacts by version, source commit, size, and SHA-256. Never download or activate an unverified executable.

## Testing expectations

Every behavior change should include tests at the lowest useful layer. Important coverage includes:

- Full-content identity, duplicate locations, renames, hard links, and files changing during hashing.
- Job idempotency, cancellation, retry, leasing, and crash recovery.
- SQLite migrations, FTS synchronization, and concurrent read/write behavior.
- XMP import, additive merge, preservation, concurrent-edit refusal, backup, and restore.
- RAW preview orientation, fallback demosaic, corruption, timeout, and worker crashes.
- Inference capability probes, malformed structured output, runtime crashes, and CPU fallback.
- Tauri command authorization and Rust/TypeScript contract compatibility.

Before committing Rust changes, run the applicable subset of:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

Before committing frontend changes, run from `ui/`:

```bash
pnpm lint
pnpm typecheck
pnpm test
pnpm build
```

If a command does not exist yet because its subsystem has not been scaffolded, add it with that subsystem rather than documenting a false success.

## Cross-platform and WSL notes

- Core development may run under WSL, but Windows Tauri packaging, WebView2 integration, Job Objects, Windows credentials, CUDA runtime packaging, and the Windows LibRaw build require a native Windows CI runner or shell.
- Build macOS artifacts only on macOS so signing and notarization can be verified.
- Build the Linux AppImage on the oldest supported glibc/WebKitGTK base image.
- Do not assume path case behavior, separators, inode availability, drive letters, shell environment inheritance, or atomic replacement semantics are identical across platforms.
- Keep generated files and dependency caches out of the repository. Do not commit models, runtimes, RAW test libraries without explicit licensing approval, databases, previews, or local application state.

## Change and commit discipline

- Keep commits focused and use imperative Conventional Commit messages when practical.
- Do not mix broad formatting or dependency upgrades with feature work.
- Preserve unrelated user changes in a dirty worktree.
- Update `docs/implementation-plan.md` in the same change when an approved architectural decision changes.
- Record material implementation discoveries and release-gate results in `docs/decisions/` as short ADRs.
- Do not claim a platform/backend is supported until its package and end-to-end smoke tests pass on that platform.

