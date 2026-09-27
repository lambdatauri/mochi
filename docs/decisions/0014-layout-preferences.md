# ADR 0014: Layout preferences

Status: accepted.

## Context

Fixed pane widths (nav 200 px, filters 230 px, details 380 px) and fixed 188 px tiles did not fit wide or narrow screens. The owner asked for a resizable sidebar and better usability.

## Decision

- The nav sidebar, Library filter pane, and image detail pane are resizable with an accessible splitter (`role="separator"`, pointer drag, arrow keys, Home/End, Enter or double-click to reset). The nav collapses to a 56 px icon rail.
- The Library has a thumbnail size slider, 120–320 px. Thumbnails are generated at 320 px (`THUMBNAIL_MAX_EDGE`), so larger tiles would upscale.
- Widths, collapse state, and tile size are per-machine presentation state stored in `localStorage` under `loupe.layout.*`, not in the SQLite `settings` table. Values are validated and clamped; unavailable storage falls back to defaults.
- The detail pane shares one stored width between Library and Groups because both use the same component.

## Consequences

- No Rust, Tauri command, or migration changes.
- Clearing WebView storage resets the layout; nothing else depends on it.
- On narrow windows the filter and detail panes shrink (down to 160 px) before the image grid drops below 240 px; resizing starts from the width actually shown.
