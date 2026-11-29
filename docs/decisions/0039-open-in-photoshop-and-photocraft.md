# ADR 0039: Open images in Photoshop or PhotoCraft

Status: accepted for implementation (owner request, 2026-11-28). Built and tested on Linux. Discovery of Photoshop under Neutron and of PhotoCraft in `/usr/bin` matches the owner's machine; the Windows and macOS discovery code is compile-checked only. Amends plan §1.2, §2.4, and §7.3.

## Context

The right-click menu opens chosen images in Lightroom Classic and LightCraft, adding them to those editors' catalogs by reference (ADR 0035). The owner also wants to open a photo in a pixel editor: Adobe Photoshop, or [PhotoCraft](https://github.com/storytold/photocraft), the open-source Photoshop counterpart from LightCraft's authors. Neither has a catalog, so there is nothing to add the image to. They open files. PhotoCraft's command line is `photocraft [FILES]…`, which opens the files as tabs in the PhotoCraft already running. Its formats are developed images (TIFF, PSD, PNG, JPEG, and others), not camera RAW. Photoshop opens RAW files through Camera Raw. On Linux the owner runs Photoshop 2026 under Neutron's Wine. Its desktop shortcut runs `neutron launch photoshop --prefix … %f`, and Neutron turns a Linux path into `Z:\…`.

## Decision

- **Menu items.** Where installed, the right-click menu offers **Open in Photoshop** and **Open in PhotoCraft** after the Lightroom Classic and LightCraft items, in the Library, Processed, group grids, and the On this day view. On a selection they act on the selection, as the other items do, up to 20 images; beyond that the item is shown disabled with the limit, since each image becomes a window or tab.
- **Files in place.** Each image is opened from its first copy that can be named on this system, in the same order as the other handoffs. Nothing is copied, and Mochi never writes the file. Whatever the editor saves is the user's action, outside Mochi's invariants. Mochi still never embeds metadata itself.
- **RAW only where it opens.** RAW and DNG files go to Photoshop but not to PhotoCraft. PhotoCraft gets only the processed images, and the toast counts the RAW files left out. If nothing is left, Mochi says PhotoCraft cannot open camera RAW files.
- **Finding the editors.**
  - PhotoCraft: `photocraft` on `PATH`, then `/usr/bin` and `/usr/local/bin`; `%ProgramFiles%\PhotoCraft` and `%LOCALAPPDATA%\Programs\PhotoCraft` on Windows; `PhotoCraft.app` on macOS.
  - Photoshop: `Photoshop.exe` under App Paths or the newest `%ProgramFiles%\Adobe\Adobe Photoshop *` on Windows; the newest `Adobe Photoshop *` application on macOS, opened with `open -a`.
  - On Linux, Photoshop is the first application-menu shortcut named "Photoshop" whose command names a Wine prefix, started with `gio launch` and the files. The Lightroom shortcut scanner is generalized for this.
- **Started, not contained.** The editor runs outside Mochi's containment, without an AppImage's bundled-library variables, and keeps running when Mochi quits, like LightCraft (ADR 0033).
- **New commands.** `get_pixel_editors` and `open_assets_in_editor(ids, editor)`, with `editor` one of `photoshop` or `photocraft`. Only the kind of a launch error is logged, never paths.

## Consequences

- With several files, `gio launch` starts the shortcut once per file (it uses `%f`), so Neutron is asked to open Photoshop several times. Photoshop is expected to pass later files to its running window; this has not been checked under Wine.
- PhotoCraft and Photoshop may write next to the original when the user saves. Mochi sees the new file at the next scan like any other.
- Choosing an editor's program by hand, and other editors (GIMP, Affinity Photo), are not covered.
