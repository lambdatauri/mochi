# Resizable layout and thumbnail size

Date: 2026-09-26. Status: approved.

## Goal

Make the desktop layout adapt to the user's screen and workflow: resizable and collapsible navigation, resizable Library filter and detail panes, and an adjustable thumbnail size. Preferences persist per machine.

This is the first of two UI milestones. A Tailwind CSS v4 migration follows as a separate change; this milestone keeps the existing `styles.css` and theme tokens so the migration converts everything at once.

## Scope

In scope:

- Resizable nav sidebar.
- Nav collapse to an icon rail.
- Resizable Library filter panel and asset detail panel.
- Thumbnail size slider in the Library.
- Persistence of all of the above in `localStorage`.

Out of scope:

- Tailwind migration (next milestone).
- Rust, Tauri command, DTO, or migration changes.
- Larger generated thumbnails. `THUMBNAIL_MAX_EDGE` stays 320 px (`loupe-core/src/preview.rs`).
- Resizing panes in Folders, Activity, or Settings. (The detail pane is resizable in Groups too, since Groups reuses the same panel.)

## Persistence

Layout preferences are per-machine presentation state, not domain data, so they live in `localStorage` rather than the SQLite `settings` table. Keys:

| Key | Type | Default | Range |
| --- | --- | --- | --- |
| `loupe.layout.navWidth` | number (px) | 200 | 160–320 |
| `loupe.layout.navCollapsed` | boolean | false | — |
| `loupe.layout.filterWidth` | number (px) | 230 | 180–400 |
| `loupe.layout.panelWidth` | number (px) | 380 | 300–640 |
| `loupe.layout.tileSize` | number (px) | 188 | 120–320, step 8 |

Every read and write is wrapped in try/catch. Missing, unparsable, non-finite, or wrong-type values fall back to the default; out-of-range numbers are clamped. The UI renders correctly when storage is disabled or throws. An ADR records this decision.

## Components

### `ui/src/usePersistentState.ts`

`usePersistentNumber(key, fallback, min, max)` returns `[value, set, commit]` and `usePersistentBoolean(key, fallback)` returns `[value, commit]`:

- `set` updates React state only (used during a drag).
- `commit` updates state and writes storage (used on drag end, keyboard step, reset, toggle).
- Initial state is read once, lazily, from storage and validated.

Pure helpers `readNumber`/`readBoolean` are exported for unit tests.

### `ui/src/components/ResizeHandle.tsx`

Props: `label`, `value`, `min`, `max`, `defaultValue`, `side: "start" | "end"`, `onChange(width)`, `onCommit(width)`.

- Renders a focusable element with `role="separator"`, `aria-orientation="vertical"`, `aria-label`, `aria-valuenow`, `aria-valuemin`, `aria-valuemax`, `tabIndex={0}`.
- Pointer: `pointerdown` records start X and width and calls `setPointerCapture`; `pointermove` computes `start + delta` (`side="end"`: pane grows with rightward drag; `side="start"`: pane grows with leftward drag), clamps, calls `onChange`; `pointerup`/`pointercancel` calls `onCommit` with the final width. `document.body` gets a `resizing` class during a drag to force `cursor: col-resize` and disable text selection.
- Keyboard: ArrowLeft/ArrowRight step 16 px in the direction that matches `side`; Home → `min`; End → `max`; Enter → `defaultValue`. Each commits.
- Double-click → `defaultValue`, committed.
- Styling: 6 px hit area straddling the pane border, transparent until hover or focus, then `var(--accent)` 2 px line; focus-visible outline uses `var(--focus)`.

### Nav sidebar (`ui/src/App.tsx`)

- `.shell` grid columns become `var(--nav-width) 1fr`; `App` sets `--nav-width` inline from state (56 px when collapsed).
- The sidebar gets `position: relative` and a `ResizeHandle` (`side="end"`, label "Resize sidebar") on its right edge, hidden while collapsed.
- A collapse toggle button beside the brand: `aria-label` "Collapse sidebar"/"Expand sidebar", `aria-expanded`, chevron icon.
- Collapsed rail: the brand shows only its initial, nav items show only icons with `title` and `aria-label` set to the section label, the footer shows the compact image count only (indexing/analysis status lines hidden; they remain reachable in Activity). The nav keeps `aria-label="Sections"`.

### Library panes (`ui/src/views/LibraryView.tsx`, `ui/src/views/AssetPanel.tsx`)

- `.filter-panel` width becomes `var(--filter-width)`; a `ResizeHandle` (`side="end"`, label "Resize filters") sits on its right edge.
- `.panel` width becomes `var(--panel-width)`; a `ResizeHandle` (`side="start"`, label "Resize details") sits on its left edge. The panel width hook lives in `AssetPanel`; switching assets keeps the width because it is stored on every commit.
- The existing `@media (max-width: 850px)` override of `.filter-panel` width is removed; the stored width applies, clamped.

### Thumbnail size (`ui/src/components/AssetGrid.tsx`, `LibraryView.tsx`)

- `AssetGrid` gains a `tileSize?: number` prop (default 188) replacing the `TILE` constant. Columns = `max(1, floor((width + GAP) / (tileSize + GAP)))`; `estimateSize` = `tileSize + 34 + GAP`; `virtualizer.measure()` runs when `tileSize` changes.
- `.tile` width and `.tile-image` height read `var(--tile)`, set inline on the scroller.
- `LibraryView` adds `<input type="range" aria-label="Thumbnail size" min=120 max=320 step=8>` to the search bar; `onChange` commits (at most 26 distinct values, so storage writes stay cheap). Groups keeps the default size.

## Error handling

Storage failures are silent and fall back to defaults. Widths are always clamped at render time, so a stale or tampered value cannot break layout. A pointer drag interrupted by `pointercancel` commits the last width.

## Testing

Vitest and Testing Library, at the lowest useful layer:

- `usePersistentState.test.ts`: default on empty storage; invalid JSON, `NaN`, wrong type fall back; out-of-range clamps; `getItem`/`setItem` throwing does not crash; `commit` writes, `set` does not.
- `ResizeHandle.test.tsx`: ARIA attributes; ArrowRight/ArrowLeft step and direction per `side`; clamping at bounds; Home/End/Enter; double-click reset; pointer drag calls `onChange` then `onCommit` once on release.
- `App.test.tsx`: collapse toggle hides labels while nav buttons keep accessible names; collapsed state and nav width survive remount via storage.
- `AssetGrid` test: column count follows `tileSize` for a mocked scroller width.
- Library test: slider changes tile size and persists.

Gates from `ui/`: `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`.

## Delivery

Focused commits:

1. Persistent state hook and resize handle, with tests.
2. Resizable and collapsible nav.
3. Resizable Library filter and detail panes.
4. Thumbnail size slider.
5. ADR `docs/decisions/0014-layout-preferences.md` and `docs/implementation-plan.md` §7.3 note on resizable panes, collapsible nav, and thumbnail size.
