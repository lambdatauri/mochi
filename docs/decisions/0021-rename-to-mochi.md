# ADR 0021: Rename Loupe to Mochi

Status: accepted.

## Context

The owner renamed the product from Loupe to Mochi and replaced the logo with an owl wearing round glasses. Version 0.5.0 shipped as Loupe, so installed copies already hold a library, caches, downloaded models, and analyses keyed by Loupe-era strings.

## Decision

- Crates, directories, binaries, the Tauri product name, window title, bundle identifier (`co.paradas.mochi`), preview URI scheme (`mochi-preview`), log file, and `MOCHI_LOG` take the new name.
- Persisted identifiers keep their Loupe spelling, because changing them would invalidate stored data:
  - Prompt contract versions (`loupe-photo-v1`..`v3`), stored with every analysis.
  - The preview generator version (`loupe-preview-1+libraw-0.22.2`), which names cached preview folders.
  - Keyword origins `loupe_ai` and `loupe_user`, constrained by released migration 0008.
- `NativePlatformPaths` uses the Mochi folders, unless only the Loupe data folder exists; then it uses the whole Loupe layout, so 0.5.0 libraries open unchanged.
- While the Loupe folders are in use, a dialog offers once per launch to rename them. Accepting writes a request file in the Loupe data folder and restarts. The next launch, before logging or the database opens anything, renames the cache, logs, and data folders in place (data last, since it decides the layout). If any rename fails after retries, for example because the previous process still holds a file, the folders already renamed are put back, the request is dropped, and the dialog reports that the Loupe folders are still in use. A Mochi folder that already exists must be empty. After a rename, model profiles recorded inside the old data folder are repointed, matching both its plain and canonical spelling.
- The logo lives in `docs/brand/`: `mochi.svg` (color, the default and the app icon), `mochi-light.svg` (dark ink for light backgrounds), and `mochi-dark.svg` (cream ink for dark backgrounds). Icons in `mochi-app/icons` are generated from the color logo with `cargo tauri icon`.
- The GitHub repository URL and the LibRaw submodule name are unchanged.

## Consequences

- The new bundle identifier makes the Windows installer treat Mochi as a different application. Uninstall Loupe 0.5.0 after installing Mochi; the library carries over through the legacy folder fallback.
- WebView storage is keyed by the identifier, so UI layout preferences and the cached theme reset once. The theme setting itself is restored from the database.
