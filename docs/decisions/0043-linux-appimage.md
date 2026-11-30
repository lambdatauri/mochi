# ADR 0043: Linux x64 AppImage

Status: accepted; Linux remains unverified until native package, inference, and quality smoke tests pass (ADR 0001).

## Context

The landing page lists installers from GitHub Releases, and Linux had none. The plan (§ Supported platforms) calls for an AppImage first, and AGENTS.md requires building it on the oldest supported glibc/WebKitGTK base.

## Decision

- `scripts/build-linux-appimage.sh` builds in an Ubuntu 22.04 container (`scripts/linux-appimage/Dockerfile`). Tauri 2 needs WebKitGTK 4.1, which first ships in 22.04 (glibc 2.35); the pinned llama.cpp Linux runtimes need glibc 2.34 (ADR 0018). Rust 1.93.1, rustup-init and Node.js 24.22.1 are pinned by SHA-256; pnpm 12.20.0 and tauri-cli 2.11.2 by version. The container runs as the host user and writes only to `target/linux-appimage/`.
- `mochi-app/tauri.appimage.conf.json` is passed with `--config` only by this build. It bundles `mochi-preview-worker` and `mochi-vision-worker` into `usr/bin` beside `mochi`, where the app looks for them, and ships `LICENSE`, `NOTICE`, `THIRD-PARTY-NOTICES.md`, and LibRaw's `LICENSE.LGPL` and `COPYRIGHT` under `usr/share/doc/mochi/` (ADR 0040, 0044). As `tauri.linux.conf.json` it would make every host build of `mochi-app` require the sidecar binaries.
- GStreamer is not bundled (`bundleMediaFramework: false`); Mochi plays no media.
- `.github/workflows/linux-appimage.yml` runs the script on the self-hosted Linux runner and attaches the AppImage and its `.sha256` to a draft prerelease, like the Windows workflow.

## Findings

- The first build produced `Mochi_0.5.0_amd64.AppImage` (90 MB). `mochi` requires at most `GLIBC_2.34`.
- linuxdeploy's GTK hook exports `GDK_BACKEND=x11`, so the AppImage runs under XWayland. On Wayland with an NVIDIA RTX 5060 Ti it started, created its library, and loaded the interface without `WEBKIT_DISABLE_DMABUF_RENDERER`, which the hand-installed build sets to avoid Gdk error 71 under native Wayland. A file placed in `apprun-hooks/` through `bundle.linux.appimage.files` is not kept, so extra AppRun hooks are not an option.
- Tauri downloads linuxdeploy and its GTK plug-in during bundling; they are build tools and are not pinned.

## Consequences

- Linux users get a downloadable build; the landing page shows it once a release with the AppImage is published.
- The AppImage is unsigned. Linux CUDA still needs the system CUDA 13 toolkit (ADR 0018).
- Not yet tested: older and non-Ubuntu distributions, X11 sessions, AMD/Intel GPUs, indexing and inference end to end from the AppImage.
