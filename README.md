<p align="center">
  <img src="docs/brand/mochi.svg" alt="Mochi logo" width="128" height="128">
</p>

<h1 align="center">Mochi</h1>

<p align="center">
  <strong>Find and organize your RAW photos with local AI.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License: AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/version-0.5.0-informational" alt="Version 0.5.0">
  <img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D6" alt="Platform: Windows 11 x64">
  <img src="https://img.shields.io/badge/status-in%20development-orange" alt="Status: in development">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%C2%B7%20Tauri%202%20%C2%B7%20React-555" alt="Built with Rust, Tauri 2, and React">
</p>

Mochi is a desktop photography library manager built with Rust, Tauri, and React. It indexes RAW and DNG files, plus TIFF exports in a separate Processed section, generates previews, and uses local image analysis to make your library searchable without changing your original photos.

<p align="center">
  <img src="docs/images/screenshot.png" alt="Mochi showing detected sequences of night-sky and aurora photos" width="900">
</p>

## Features

- **One image, multiple copies.** Full-file BLAKE3 hashing identifies byte-identical photos across folders and reuses their previews and analysis.
- **Browse and search.** Explore a preview grid with text search and filters for capture dates, camera, lens, exposure settings, tags, categories, and groups.
- **Local image analysis.** Generate descriptions, tags, and categories through a supervised `llama.cpp` sidecar. Choose the images or groups to analyze and manage progress in Activity.
- **Collections.** Organize logical images into named groups with group tags.
- **Duplicates and sequences.** Review files stored in more than one place, and find interval sequences such as timelapses.
- **On this day.** Revisit photos taken on today's date in earlier years.
- **Hand off to your editor.** Open images or groups in Lightroom Classic, LightCraft, Photoshop, or PhotoCraft without copying originals.
- **AI setup inside the app.** Review downloads before starting; model and runtime files are checked against pinned sizes and SHA-256 hashes. Windows and Linux x64 setup includes CPU fallback alongside CUDA where applicable; Linux CUDA uses the system CUDA toolkit.
- **Storage controls.** Manage folders, retain orphaned image records, move managed storage, and export the library database.
- **Compact previews.** LibRaw runs in a separate worker process and produces WebP previews and thumbnails. Existing JPEG previews can be converted in the background.

## Project status

Mochi is under active development. The current application version is **0.5.0**, and Windows 11 x64 is the first release target. Native Windows installer scripts are included, and a Linux x64 AppImage can be built in a container (ADR 0043); Linux is not yet certified, and macOS packaging remains a later milestone.

Packaging and end-to-end smoke tests are required before a platform or inference backend is certified. CUDA feasibility results apply to the tested configuration; CPU remains a quality-unverified fallback. The original inference quality gate used JPEG previews, so the newer WebP pipeline needs a quality recheck before release certification.

The MVP focuses on proprietary RAW and DNG files, with TIFF exports tracked as processed images (ADR 0034). JPEG and HEIC indexing, semantic search, face recognition, RAW editing, and cloud inference are outside its scope. Lightroom metadata interoperability is designed around XMP only; a group can also be opened in Lightroom Classic as a collection, by reference, through Mochi's opt-in plug-in (ADR 0030). XMP import code exists, while complete application integration and safe opt-in sidecar write-back remain development work.

## Privacy and original files

- Image analysis runs locally. Photo content is not sent to a cloud inference service.
- Application, model, and runtime downloads require user approval.
- Original image bytes are never modified. Mochi keeps its index, previews, and analysis separately.
- Mochi does not access Lightroom `.lrcat` databases or embed metadata into original images.
- The XMP write-back design permits only opt-in, conflict-aware sidecar updates for proprietary RAW files, preserving metadata Mochi did not write. DNG synchronization is import-only.

## Build on Windows

Prerequisites:

- Git with submodule support.
- A current stable Rust toolchain for `x86_64-pc-windows-msvc`.
- Visual Studio C++ Build Tools and a Windows SDK for Rust's native dependencies and LibRaw.
- Node.js compatible with the pinned Vite version, plus pnpm.
- Tauri CLI 2 (`cargo install tauri-cli --version '^2' --locked`).
- Microsoft Edge WebView2 Runtime to run the app; the installer is configured to bootstrap it when needed.

Clone with the LibRaw submodule:

```sh
git clone --recurse-submodules https://github.com/lambdatauri/mochi.git
cd mochi
```

For an existing checkout, run `git submodule update --init --recursive`.

Build the frontend and the native Windows installer from PowerShell:

```powershell
pnpm --dir ui install --frozen-lockfile
pnpm --dir ui build
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-windows-installer.ps1
```

The script builds and bundles the preview worker, creates a per-user NSIS installer under `target/windows/x86_64-pc-windows-msvc/release/bundle/nsis/`, and prints its SHA-256 digest. Models and inference runtimes are configured separately through the app's Settings screen.

From WSL, with the native Windows prerequisites installed, use the wrapper:

```sh
bash scripts/build-windows-installer.sh
```

It builds the frontend in WSL and invokes native Windows tools for packaging. WSL tests alone do not establish Windows support.

## Build the Linux AppImage

With Docker installed, from a checkout that includes the LibRaw submodule:

```sh
bash scripts/build-linux-appimage.sh
```

The script builds in an Ubuntu 22.04 container, so the AppImage runs on distributions with glibc 2.35 or later and WebKitGTK 4.1. It writes `target/linux-appimage/release/bundle/appimage/Mochi_<version>_amd64.AppImage` and a `.sha256` file next to it.

## Checks

Run Rust formatting from the repository root:

```sh
cargo fmt --all -- --check
```

On native Windows, the test script prepares the preview sidecar and runs workspace Clippy and tests:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-windows.ps1
```

Frontend checks:

```sh
pnpm --dir ui lint
pnpm --dir ui typecheck
pnpm --dir ui test
pnpm --dir ui build
```

Feasibility tooling tests:

```sh
python3 -m unittest discover -s scripts/tests
```

## Architecture

Rust owns domain rules, persistence, background jobs, filesystem access, and inference orchestration. React and TypeScript render the interface through narrow Tauri commands and events. SQLite is the authoritative state store; LibRaw and `llama.cpp` run outside the application process.

| Area | Workspace packages |
| --- | --- |
| Desktop shell and presentation | `mochi-app`, `ui` |
| Domain types and platform adapters | `mochi-core`, `mochi-platform` |
| Persistence and background work | `mochi-db`, `mochi-jobs` |
| Discovery, hashing, and previews | `mochi-indexer`, `mochi-cache`, `mochi-preview-worker` |
| Local inference and artifacts | `mochi-inference`, `mochi-vision-worker` |
| XMP interoperability | `mochi-xmp` |

## Documentation

- [Website](https://lambdatauri.github.io/mochi/) — landing page and installer downloads (source in `site/`).
- [Implementation plan](docs/implementation-plan.md) — approved product and technical specification, including planned features.
- [Architecture decisions](docs/decisions/) — implementation decisions and release-gate evidence.
- [Feasibility gate](docs/feasibility-gate.md) — inference validation procedure.
- [End-to-end test plan](docs/e2e-test-plan.md) — application verification scenarios.
- [Contributor instructions](AGENTS.md) — boundaries, invariants, and required checks.

## License

Mochi is licensed under the [GNU Affero General Public License v3.0](LICENSE) (`AGPL-3.0-only`). Copyright 2026 Jose Paradas; see [NOTICE](NOTICE). Versions published before this change remain available under Apache-2.0 (ADR 0044).

Third-party components keep their own licenses. LibRaw is used under LGPL-2.1, and models and runtimes are downloaded only after you approve them; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
