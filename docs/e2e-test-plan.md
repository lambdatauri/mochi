# End-to-end test work

The Bonsai feasibility gate is closed. The app still lacks inference, editing, search, and XMP write-back commands, so their packaged flows wait for those features. Native release support still requires packaged smoke tests on each target platform.

## Runnable service flows

1. **Source lifecycle** — `mochi-app/tests/indexing.rs` and, when a defect is found, the owning repository module. Add a source, hash byte-identical copies once, restart without duplicate work, disconnect one source while another stays online, retry while offline, reconnect, and reconcile a file deleted during the outage. Check source and asset availability, job identity, and library counts. Run `cargo test -p mochi-app --test indexing`.
2. **Preview pipeline** — `mochi-app/tests/previews.rs`. Extend the existing fake-worker flow to restart with a persisted preview, verify its cache bytes, and prove no second preview job runs for a duplicate or unchanged rescan. Keep real RAW fixture checks separate and opt-in. Run `cargo test -p mochi-app --test previews`.
3. **Analysis persistence** — a new test in `mochi-app/tests/`, after inference jobs and scope commands are wired. Use a deterministic inference provider. Prove one analysis per logical image, user edits surviving re-analysis and restart, and search projection updating in the same transaction. Do not depend on a downloaded model.

Each test uses temporary files and SQLite, waits on persisted job state with a deadline, and leaves originals byte-identical. Owners of these tasks should use separate test files or coordinate edits to shared helpers.

## Packaged application flows

After the relevant Tauri commands and UI exist, add Playwright coverage for add source, deduplicated grid, user-scoped analysis, edit and search, bulk undo, XMP conflict refusal, restart, and reconnect. Run on native Windows first, then macOS and Linux packaging targets. Use a clean app profile and licensed fixtures; verify original hashes before and after. Keep support-matrix rows uncertified until package and inference smoke tests pass.

Before merging a behavior change, run the applicable workspace format, clippy, and test gates from `AGENTS.md`. Run the UI lint, typecheck, test, and build gates when its files change.
