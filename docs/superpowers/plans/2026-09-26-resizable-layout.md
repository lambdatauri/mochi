# Resizable Layout and Thumbnail Size Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Resizable and collapsible nav sidebar, resizable Library filter and detail panes, and an adjustable thumbnail size, all persisted per machine.

**Architecture:** A small `localStorage`-backed state hook plus one accessible `ResizeHandle` component (`role="separator"`, pointer and keyboard) drive every pane. Pane widths apply as inline widths or CSS variables; `AssetGrid` takes a `tileSize` prop instead of a constant. Frontend only — no Rust, Tauri command, or DTO changes.

**Tech Stack:** React 19, TypeScript (strict, `exactOptionalPropertyTypes`), Vite, Vitest + Testing Library (jsdom), TanStack Virtual, plain CSS with existing theme tokens.

**Spec:** `docs/superpowers/specs/2026-09-26-resizable-layout-design.md`

## Global Constraints

- All commands run from `ui/`. Gates before every commit: `pnpm lint`, `pnpm typecheck`, `pnpm test`; `pnpm build` in the final task.
- No new dependencies. No Tailwind (next milestone). New CSS goes in `ui/src/styles.css` and uses only existing tokens (`--surface`, `--line`, `--accent`, `--focus`, `--muted`, `--text`, `--hover`).
- Storage keys and ranges, verbatim from the spec:
  - `mochi.layout.navWidth`: default 200, range 160–320
  - `mochi.layout.navCollapsed`: default false
  - `mochi.layout.filterWidth`: default 230, range 180–400
  - `mochi.layout.panelWidth`: default 380, range 300–640
  - `mochi.layout.tileSize`: default 188, range 120–320, step 8
- Collapsed nav rail width: 56 px. Keyboard resize step: 16 px.
- Every `localStorage` access is wrapped in try/catch and falls back to the default; stored numbers are clamped.
- Commit messages: imperative Conventional Commits, no attribution trailers.
- Deviation from spec, recorded in Task 5: the detail-panel width hook lives inside `AssetPanel`, so the detail panel is resizable in Groups too (it is the same component); the thumbnail slider commits on every change (≤ 26 distinct values) instead of splitting `set`/`commit`.

## Review Focus

1. A pane unmounts mid-drag (user closes the detail panel or navigates while dragging): the `resizing` class must not stay on `<body>`, or text selection and cursors break app-wide. Pinned in Task 1.
2. Right-click or middle-click on a handle must not start a drag. Pinned in Task 1.
3. A drag interrupted by `pointercancel` (window loses capture, touch cancel) must still commit the last width. Pinned in Task 1.
4. Collapsed nav: every nav button keeps an accessible name, and expanding restores the labels. Pinned in Task 2.
5. Small window with every pane at maximum width must keep the image grid visible: panes cap at `40vw`. jsdom has no layout, so this is a manual check in Task 3 Step 7.

---

## File Structure

- Create `ui/src/usePersistentState.ts` — `clamp`, `readNumber`, `readBoolean`, `usePersistentNumber`, `usePersistentBoolean`. Storage access only.
- Create `ui/src/usePersistentState.test.ts`
- Create `ui/src/layout.ts` — pane constants (`NAV_PANE`, `FILTER_PANE`, `DETAIL_PANE`, `TILE_SIZE`, `NAV_COLLAPSED_KEY`, `NAV_RAIL_WIDTH`) and `usePaneWidth`.
- Create `ui/src/components/ResizeHandle.tsx` — the separator component.
- Create `ui/src/components/ResizeHandle.test.tsx`
- Create `ui/src/components/AssetGrid.test.tsx` — column math under `tileSize`.
- Modify `ui/src/App.tsx` — nav width, collapse toggle, icon rail.
- Modify `ui/src/views/LibraryView.tsx` — filter pane wrapper, thumbnail slider.
- Modify `ui/src/views/AssetPanel.tsx` — detail pane wrapper and handle.
- Modify `ui/src/components/AssetGrid.tsx` — `tileSize` prop.
- Modify `ui/src/styles.css` — handle, rail, pane wrapper, tile variable.
- Modify `ui/src/App.test.tsx`, `ui/src/views/ActivitySettings.test.tsx`, `ui/src/views/FoldersStorage.test.tsx` — virtualizer mock gains `measure`; Settings index assertion; new tests.
- Create `docs/decisions/0014-layout-preferences.md`; modify `docs/implementation-plan.md` §7.3 and the spec.

---

### Task 1: Persistent state hook, layout constants, and resize handle

**Files:**
- Create: `ui/src/usePersistentState.ts`
- Create: `ui/src/layout.ts`
- Create: `ui/src/components/ResizeHandle.tsx`
- Modify: `ui/src/styles.css` (append)
- Test: `ui/src/usePersistentState.test.ts`, `ui/src/components/ResizeHandle.test.tsx`

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `clamp(value: number, min: number, max: number): number`
  - `readNumber(key: string, fallback: number, min: number, max: number): number`
  - `readBoolean(key: string, fallback: boolean): boolean`
  - `usePersistentNumber(key, fallback, min, max): readonly [value: number, set: (n: number) => void, commit: (n: number) => void]` — `set` changes state only; `commit` changes state and writes storage.
  - `usePersistentBoolean(key, fallback): readonly [value: boolean, commit: (b: boolean) => void]`
  - `type Pane = { key: string; fallback: number; min: number; max: number }`
  - `NAV_PANE`, `FILTER_PANE`, `DETAIL_PANE`, `TILE_SIZE` (a `Pane` plus `step: 8`), `NAV_COLLAPSED_KEY`, `NAV_RAIL_WIDTH = 56`
  - `usePaneWidth(pane: Pane): { width: number; handleProps: PaneHandleProps }` where `PaneHandleProps = Pick<ResizeHandleProps, "value" | "min" | "max" | "defaultValue" | "onChange" | "onCommit">`
  - `ResizeHandle(props: ResizeHandleProps)` with `ResizeHandleProps = { label: string; value: number; min: number; max: number; defaultValue: number; side: "start" | "end"; onChange: (width: number) => void; onCommit: (width: number) => void }`. Renders `div.resize-handle.<side>`.

- [ ] **Step 1: Write the failing hook tests**

Create `ui/src/usePersistentState.test.ts`:

```ts
import { act, renderHook } from "@testing-library/react";

import { readBoolean, readNumber, usePersistentBoolean, usePersistentNumber } from "./usePersistentState";

beforeEach(() => localStorage.clear());
afterEach(() => vi.restoreAllMocks());

it("reads the default when nothing is stored", () => {
  expect(readNumber("k", 200, 100, 300)).toBe(200);
  expect(readBoolean("b", false)).toBe(false);
});

it("falls back on unparsable or mistyped values", () => {
  for (const raw of ["not json", "NaN", "\"250\"", "true", "null", "[]"]) {
    localStorage.setItem("k", raw);
    expect(readNumber("k", 200, 100, 300)).toBe(200);
  }
  localStorage.setItem("b", "1");
  expect(readBoolean("b", false)).toBe(false);
});

it("clamps stored numbers into range", () => {
  localStorage.setItem("k", "9999");
  expect(readNumber("k", 200, 100, 300)).toBe(300);
  localStorage.setItem("k", "-5");
  expect(readNumber("k", 200, 100, 300)).toBe(100);
});

it("survives storage that throws", () => {
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
  const { result } = renderHook(() => usePersistentNumber("k", 200, 100, 300));
  expect(result.current[0]).toBe(200);
  act(() => result.current[2](250));
  expect(result.current[0]).toBe(250);
});

it("writes only on commit, clamped", () => {
  const { result } = renderHook(() => usePersistentNumber("k", 200, 100, 300));
  act(() => result.current[1](260));
  expect(result.current[0]).toBe(260);
  expect(localStorage.getItem("k")).toBeNull();
  act(() => result.current[2](999));
  expect(result.current[0]).toBe(300);
  expect(localStorage.getItem("k")).toBe("300");
});

it("persists a boolean", () => {
  const { result, unmount } = renderHook(() => usePersistentBoolean("b", false));
  act(() => result.current[1](true));
  expect(localStorage.getItem("b")).toBe("true");
  unmount();
  expect(renderHook(() => usePersistentBoolean("b", false)).result.current[0]).toBe(true);
});
```

- [ ] **Step 2: Run to verify failure**

Run: `pnpm test src/usePersistentState.test.ts`
Expected: FAIL, cannot resolve `./usePersistentState`.

- [ ] **Step 3: Implement the hook**

Create `ui/src/usePersistentState.ts`:

```ts
import { useCallback, useState } from "react";

export const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

function read(key: string): unknown {
  try {
    const raw = localStorage.getItem(key);
    return raw === null ? undefined : JSON.parse(raw);
  } catch {
    return undefined;
  }
}

function write(key: string, value: unknown) {
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* Storage may be disabled. */ }
}

/** A stored number clamped into range, or `fallback` when missing or invalid. */
export function readNumber(key: string, fallback: number, min: number, max: number): number {
  const value = read(key);
  return typeof value === "number" && Number.isFinite(value) ? clamp(value, min, max) : fallback;
}

export function readBoolean(key: string, fallback: boolean): boolean {
  const value = read(key);
  return typeof value === "boolean" ? value : fallback;
}

/**
 * A per-machine layout number. `set` changes it for this session only, such
 * as during a drag; `commit` also stores it.
 */
export function usePersistentNumber(key: string, fallback: number, min: number, max: number) {
  const [value, setValue] = useState(() => readNumber(key, fallback, min, max));
  const set = useCallback((next: number) => setValue(clamp(next, min, max)), [min, max]);
  const commit = useCallback((next: number) => {
    const clamped = clamp(next, min, max);
    setValue(clamped);
    write(key, clamped);
  }, [key, min, max]);
  return [value, set, commit] as const;
}

export function usePersistentBoolean(key: string, fallback: boolean) {
  const [value, setValue] = useState(() => readBoolean(key, fallback));
  const commit = useCallback((next: boolean) => { setValue(next); write(key, next); }, [key]);
  return [value, commit] as const;
}
```

- [ ] **Step 4: Run hook tests**

Run: `pnpm test src/usePersistentState.test.ts`
Expected: PASS (6 tests).

- [ ] **Step 5: Write the failing handle tests**

Create `ui/src/components/ResizeHandle.test.tsx`:

```tsx
import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";

import { ResizeHandle } from "./ResizeHandle";

function Harness({ side = "end", onCommit = () => undefined }: {
  side?: "start" | "end"; onCommit?: (width: number) => void;
}) {
  const [value, setValue] = useState(200);
  return <ResizeHandle label="Resize pane" value={value} min={100} max={300} defaultValue={200}
    side={side} onChange={setValue} onCommit={(width) => { setValue(width); onCommit(width); }} />;
}

const handle = () => screen.getByRole("separator", { name: "Resize pane" });

afterEach(() => document.body.classList.remove("resizing"));

it("exposes separator semantics", () => {
  render(<Harness />);
  expect(handle()).toHaveAttribute("aria-orientation", "vertical");
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  expect(handle()).toHaveAttribute("aria-valuemin", "100");
  expect(handle()).toHaveAttribute("aria-valuemax", "300");
  expect(handle()).toHaveAttribute("tabindex", "0");
});

it("steps with the arrow keys toward the pane's growing edge", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "216");
  expect(onCommit).toHaveBeenLastCalledWith(216);
  fireEvent.keyDown(handle(), { key: "ArrowLeft" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("grows a start-side pane with ArrowLeft", () => {
  render(<Harness side="start" />);
  fireEvent.keyDown(handle(), { key: "ArrowLeft" });
  expect(handle()).toHaveAttribute("aria-valuenow", "216");
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("jumps with Home and End, clamps, and resets with Enter or double-click", () => {
  render(<Harness />);
  fireEvent.keyDown(handle(), { key: "End" });
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "300");
  fireEvent.keyDown(handle(), { key: "Home" });
  expect(handle()).toHaveAttribute("aria-valuenow", "100");
  fireEvent.keyDown(handle(), { key: "Enter" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  fireEvent.keyDown(handle(), { key: "End" });
  fireEvent.doubleClick(handle());
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("resizes live while dragging and commits once on release", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  expect(document.body).toHaveClass("resizing");
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 540 });
  expect(handle()).toHaveAttribute("aria-valuenow", "240");
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 900 });
  expect(handle()).toHaveAttribute("aria-valuenow", "300");
  expect(onCommit).not.toHaveBeenCalled();
  fireEvent.pointerUp(handle(), { pointerId: 1, clientX: 900 });
  expect(onCommit).toHaveBeenCalledTimes(1);
  expect(onCommit).toHaveBeenCalledWith(300);
  expect(document.body).not.toHaveClass("resizing");
});

it("drags a start-side pane wider when moving left", () => {
  render(<Harness side="start" />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 460 });
  expect(handle()).toHaveAttribute("aria-valuenow", "240");
});

it("ignores secondary buttons", () => {
  render(<Harness />);
  fireEvent.pointerDown(handle(), { button: 2, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 540 });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  expect(document.body).not.toHaveClass("resizing");
});

it("commits the last width when the pointer is cancelled", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 520 });
  fireEvent.pointerCancel(handle(), { pointerId: 1 });
  expect(onCommit).toHaveBeenCalledWith(220);
});

it("clears the drag cursor when unmounted mid-drag", () => {
  const { unmount } = render(<Harness />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  unmount();
  expect(document.body).not.toHaveClass("resizing");
});
```

- [ ] **Step 6: Run to verify failure**

Run: `pnpm test src/components/ResizeHandle.test.tsx`
Expected: FAIL, cannot resolve `./ResizeHandle`.

- [ ] **Step 7: Implement the handle**

Create `ui/src/components/ResizeHandle.tsx`:

```tsx
import { useEffect, useRef, type KeyboardEvent, type PointerEvent } from "react";

import { clamp } from "../usePersistentState";

const STEP = 16;

export type ResizeHandleProps = {
  label: string;
  value: number;
  min: number;
  max: number;
  defaultValue: number;
  /** The pane edge the handle sits on: an "end" pane grows rightward, a "start" pane leftward. */
  side: "start" | "end";
  /** A live width during a drag; not stored. */
  onChange: (width: number) => void;
  /** A settled width to store. */
  onCommit: (width: number) => void;
};

/** A vertical splitter that resizes its pane by pointer or keyboard. */
export function ResizeHandle({ label, value, min, max, defaultValue, side, onChange, onCommit }: ResizeHandleProps) {
  const drag = useRef<{ x: number; width: number; last: number } | null>(null);
  const direction = side === "end" ? 1 : -1;

  // A pane can unmount mid-drag; never leave the page stuck in resize mode.
  useEffect(() => () => document.body.classList.remove("resizing"), []);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    drag.current = { x: event.clientX, width: value, last: value };
    event.currentTarget.setPointerCapture?.(event.pointerId);
    document.body.classList.add("resizing");
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current === null) return;
    current.last = clamp(current.width + (event.clientX - current.x) * direction, min, max);
    onChange(current.last);
  };
  const onPointerEnd = () => {
    const current = drag.current;
    if (current === null) return;
    drag.current = null;
    document.body.classList.remove("resizing");
    onCommit(current.last);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const next = event.key === "ArrowRight" ? value + STEP * direction
      : event.key === "ArrowLeft" ? value - STEP * direction
      : event.key === "Home" ? min
      : event.key === "End" ? max
      : event.key === "Enter" ? defaultValue
      : null;
    if (next === null) return;
    event.preventDefault();
    onCommit(clamp(next, min, max));
  };

  return <div className={`resize-handle ${side}`} role="separator" aria-orientation="vertical"
    aria-label={label} aria-valuenow={value} aria-valuemin={min} aria-valuemax={max} tabIndex={0}
    onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerEnd}
    onPointerCancel={onPointerEnd} onKeyDown={onKeyDown} onDoubleClick={() => onCommit(defaultValue)} />;
}
```

- [ ] **Step 8: Add layout constants and `usePaneWidth`**

Create `ui/src/layout.ts`:

```ts
import type { ResizeHandleProps } from "./components/ResizeHandle";
import { usePersistentNumber } from "./usePersistentState";

/** A resizable pane's stored width: storage key, default, and bounds in CSS pixels. */
export type Pane = { key: string; fallback: number; min: number; max: number };

export const NAV_PANE: Pane = { key: "mochi.layout.navWidth", fallback: 200, min: 160, max: 320 };
export const FILTER_PANE: Pane = { key: "mochi.layout.filterWidth", fallback: 230, min: 180, max: 400 };
export const DETAIL_PANE: Pane = { key: "mochi.layout.panelWidth", fallback: 380, min: 300, max: 640 };
/** Thumbnails are generated at 320 px (THUMBNAIL_MAX_EDGE), so tiles stop there. */
export const TILE_SIZE = { key: "mochi.layout.tileSize", fallback: 188, min: 120, max: 320, step: 8 } as const;
export const NAV_COLLAPSED_KEY = "mochi.layout.navCollapsed";
export const NAV_RAIL_WIDTH = 56;

export type PaneHandleProps = Pick<ResizeHandleProps, "value" | "min" | "max" | "defaultValue" | "onChange" | "onCommit">;

export function usePaneWidth(pane: Pane): { width: number; handleProps: PaneHandleProps } {
  const [width, set, commit] = usePersistentNumber(pane.key, pane.fallback, pane.min, pane.max);
  return {
    width,
    handleProps: { value: width, min: pane.min, max: pane.max, defaultValue: pane.fallback, onChange: set, onCommit: commit },
  };
}
```

- [ ] **Step 9: Append handle CSS**

Append to `ui/src/styles.css`:

```css
.resize-handle { position: absolute; top: 0; bottom: 0; z-index: 5; width: 6px; cursor: col-resize; touch-action: none; }
.resize-handle.end { right: -3px; }
.resize-handle.start { left: -3px; }
.resize-handle::after { content: ""; position: absolute; top: 0; bottom: 0; left: 2px; width: 2px; background: transparent; transition: background 120ms; }
.resize-handle:hover::after, .resize-handle:active::after, .resize-handle:focus-visible::after { background: var(--accent); }
.resize-handle:focus-visible { outline: 2px solid var(--focus); outline-offset: -2px; }
body.resizing, body.resizing * { cursor: col-resize; user-select: none; }
.pane-wrap { position: relative; display: flex; flex: none; min-height: 0; max-width: 40vw; }
```

- [ ] **Step 10: Run tests and gates**

Run: `pnpm test src/usePersistentState.test.ts src/components/ResizeHandle.test.tsx && pnpm lint && pnpm typecheck`
Expected: all PASS, no lint or type errors.

- [ ] **Step 11: Commit**

```bash
git add src/usePersistentState.ts src/usePersistentState.test.ts src/layout.ts src/components/ResizeHandle.tsx src/components/ResizeHandle.test.tsx src/styles.css
git commit -m "feat(ui): add persisted layout state and an accessible resize handle"
```

---

### Task 2: Resizable and collapsible nav sidebar

**Files:**
- Modify: `ui/src/App.tsx` (the `App` component and a new `ChevronIcon`)
- Modify: `ui/src/styles.css:89-96` (`.shell`, `.sidebar`, `.brand`, `.nav-item`, `.sidebar-footer`) and append rail rules
- Test: `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: `usePaneWidth`, `NAV_PANE`, `NAV_COLLAPSED_KEY`, `NAV_RAIL_WIDTH` from `./layout`; `usePersistentBoolean` from `./usePersistentState`; `ResizeHandle` from `./components/ResizeHandle`.
- Produces: `.shell` carries `--nav-width` inline and class `nav-collapsed` when collapsed; toggle button named "Collapse sidebar" / "Expand sidebar"; separator named "Resize sidebar".

- [ ] **Step 1: Fix the Settings index assertion**

The new toggle button is the first button in the nav. In `ui/src/App.test.tsx`, test "puts Settings last and saves a light theme", replace:

```tsx
  expect(nav.querySelectorAll("button")[4]).toHaveTextContent("Settings");
```

with:

```tsx
  expect([...nav.querySelectorAll("button")].at(-1)).toHaveTextContent("Settings");
```

- [ ] **Step 2: Write the failing nav tests**

Append to `ui/src/App.test.tsx`:

```tsx
const renderShell = () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 1234 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  return render(<ThemeProvider><App /></ThemeProvider>);
};

it("collapses the sidebar to an icon rail that keeps accessible names", async () => {
  const { unmount } = renderShell();
  const nav = screen.getByRole("navigation", { name: "Sections" });
  await userEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
  expect(nav).not.toHaveTextContent("Library");
  for (const name of ["Library", "Groups", "Folders", "Activity", "Settings"]) {
    expect(screen.getByRole("button", { name })).toHaveAttribute("title", name);
  }
  expect(screen.queryByRole("separator", { name: "Resize sidebar" })).not.toBeInTheDocument();
  expect(document.querySelector(".shell")).toHaveClass("nav-collapsed");
  expect((document.querySelector(".shell") as HTMLElement).style.getPropertyValue("--nav-width")).toBe("56px");
  expect(localStorage.getItem("mochi.layout.navCollapsed")).toBe("true");
  unmount();

  renderShell();
  await userEvent.click(screen.getByRole("button", { name: "Expand sidebar" }));
  expect(screen.getByRole("navigation", { name: "Sections" })).toHaveTextContent("Library");
  expect(screen.getByRole("button", { name: "Library" })).not.toHaveAttribute("title");
});

it("restores and stores the sidebar width", () => {
  localStorage.setItem("mochi.layout.navWidth", "260");
  renderShell();
  const shell = document.querySelector(".shell") as HTMLElement;
  expect(shell.style.getPropertyValue("--nav-width")).toBe("260px");
  const handle = screen.getByRole("separator", { name: "Resize sidebar" });
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(shell.style.getPropertyValue("--nav-width")).toBe("276px");
  expect(localStorage.getItem("mochi.layout.navWidth")).toBe("276");
});
```

- [ ] **Step 3: Run to verify failure**

Run: `pnpm test src/App.test.tsx`
Expected: the two new tests FAIL (no "Collapse sidebar" button, no separator); all others PASS.

- [ ] **Step 4: Implement nav width and collapse**

In `ui/src/App.tsx`:

Change the React import and add imports:

```tsx
import { useState, type CSSProperties } from "react";
```

```tsx
import { ResizeHandle } from "./components/ResizeHandle";
import { NAV_COLLAPSED_KEY, NAV_PANE, NAV_RAIL_WIDTH, usePaneWidth } from "./layout";
import { usePersistentBoolean } from "./usePersistentState";
```

Add after `NavIcon`:

```tsx
function ChevronIcon({ collapsed }: { collapsed: boolean }) {
  return <svg className="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={collapsed ? "m9 6 6 6-6 6" : "m15 6-6 6 6 6"} />
  </svg>;
}
```

In `App`, after the `landed` state block, add:

```tsx
  const nav = usePaneWidth(NAV_PANE);
  const [collapsed, setCollapsed] = usePersistentBoolean(NAV_COLLAPSED_KEY, false);
  const navItem = (id: Section, label: string) => (
    <button
      key={id}
      type="button"
      className={id === section ? "nav-item active" : "nav-item"}
      aria-current={id === section ? "page" : undefined}
      aria-label={collapsed ? label : undefined}
      title={collapsed ? label : undefined}
      onClick={() => setSection(id)}
    >
      <NavIcon section={id} />{!collapsed && label}
    </button>
  );
```

Replace the `<div className="shell">` … `</nav>` block with:

```tsx
    <div className={collapsed ? "shell nav-collapsed" : "shell"}
      style={{ "--nav-width": `${collapsed ? NAV_RAIL_WIDTH : nav.width}px` } as CSSProperties}>
      <nav className="sidebar" aria-label="Sections">
        <div className="sidebar-header">
          <div className="brand">{collapsed ? "L" : "Mochi"}</div>
          <button type="button" className="nav-toggle" aria-expanded={!collapsed}
            aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
            onClick={() => setCollapsed(!collapsed)}>
            <ChevronIcon collapsed={collapsed} />
          </button>
        </div>
        {SECTIONS.map(({ id, label }) => navItem(id, label))}
        <div className="sidebar-footer">
          {dashboard !== null && (collapsed
            ? <div title={`${formatCount(dashboard.uniqueImages)} images`}>{formatCount(dashboard.uniqueImages)}</div>
            : <>
              <div>{formatCount(dashboard.uniqueImages)} images</div>
              <IndexingFooter dashboard={dashboard} />
              <AnalysisFooter analysis={dashboard.analysis} />
            </>)}
        </div>
        {navItem("settings", "Settings")}
        {!collapsed && <ResizeHandle label="Resize sidebar" side="end" {...nav.handleProps} />}
      </nav>
```

(The `<main className="content">` block below it is unchanged.)

- [ ] **Step 5: Update nav CSS**

In `ui/src/styles.css`, replace these existing lines:

```css
.shell { display: grid; grid-template-columns: 200px 1fr; height: 100vh; }
.sidebar { display: flex; flex-direction: column; gap: 2px; padding: 16px 10px; background: var(--surface); border-right: 1px solid var(--line); }
.brand { font-size: 17px; font-weight: 700; padding: 4px 10px 18px; letter-spacing: 0.02em; }
```

with:

```css
.shell { display: grid; grid-template-columns: var(--nav-width, 200px) 1fr; height: 100vh; }
.sidebar { position: relative; min-width: 0; display: flex; flex-direction: column; gap: 2px; padding: 16px 10px; background: var(--surface); border-right: 1px solid var(--line); }
.sidebar-header { display: flex; align-items: center; justify-content: space-between; gap: 4px; padding: 4px 0 18px 10px; }
.brand { font-size: 17px; font-weight: 700; letter-spacing: 0.02em; }
.nav-toggle { display: grid; place-items: center; padding: 4px; border: 0; background: transparent; color: var(--muted); }
.nav-toggle:hover:not(:disabled) { color: var(--text); }
```

Append:

```css
.nav-collapsed .sidebar { padding: 16px 6px; }
.nav-collapsed .sidebar-header { flex-direction: column; padding: 4px 0 18px; }
.nav-collapsed .nav-item { justify-content: center; padding: 8px 0; }
.nav-collapsed .sidebar-footer { padding: 10px 0; text-align: center; }
```

- [ ] **Step 6: Run tests and gates**

Run: `pnpm test && pnpm lint && pnpm typecheck`
Expected: all PASS.

- [ ] **Step 7: Commit**

```bash
git add src/App.tsx src/App.test.tsx src/styles.css
git commit -m "feat(ui): resize and collapse the navigation sidebar"
```

---

### Task 3: Resizable Library filter and detail panes

**Files:**
- Modify: `ui/src/views/LibraryView.tsx` (return block: wrap `<FilterPanel>`)
- Modify: `ui/src/views/AssetPanel.tsx` (return block: wrap `<aside className="panel">`)
- Modify: `ui/src/styles.css` (`.panel`, `.filter-panel`, and the `@media (max-width: 850px)` rule)
- Test: `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: `usePaneWidth`, `FILTER_PANE`, `DETAIL_PANE` from `../layout`; `ResizeHandle`; `.pane-wrap` CSS from Task 1.
- Produces: separators named "Resize filters" and "Resize details"; each pane wrapped in `div.pane-wrap` with inline `width`.

- [ ] **Step 1: Write the failing pane tests**

Add `import { AssetPanel } from "./views/AssetPanel";` to the imports of `ui/src/App.test.tsx`, then append:

```tsx
it("restores and stores the filter pane width", async () => {
  localStorage.setItem("mochi.layout.filterWidth", "300");
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const handle = screen.getByRole("separator", { name: "Resize filters" });
  expect(handle).toHaveAttribute("aria-valuenow", "300");
  expect(handle.parentElement).toHaveStyle({ width: "300px" });
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.parentElement).toHaveStyle({ width: "316px" });
  expect(localStorage.getItem("mochi.layout.filterWidth")).toBe("316");
});

it("grows the detail pane leftward and keeps its width", () => {
  invoke.mockImplementation(() => new Promise(() => undefined));
  const { unmount } = render(<AssetPanel assetId="a" version={0} onClose={() => undefined} />);
  const handle = screen.getByRole("separator", { name: "Resize details" });
  expect(handle).toHaveAttribute("aria-valuenow", "380");
  fireEvent.keyDown(handle, { key: "ArrowLeft" });
  expect(handle.parentElement).toHaveStyle({ width: "396px" });
  unmount();
  render(<AssetPanel assetId="b" version={0} onClose={() => undefined} />);
  expect(screen.getByRole("separator", { name: "Resize details" })).toHaveAttribute("aria-valuenow", "396");
});
```

- [ ] **Step 2: Run to verify failure**

Run: `pnpm test src/App.test.tsx`
Expected: the two new tests FAIL (no separators).

- [ ] **Step 3: Wrap the filter panel**

In `ui/src/views/LibraryView.tsx`, add imports:

```tsx
import { ResizeHandle } from "../components/ResizeHandle";
import { FILTER_PANE, usePaneWidth } from "../layout";
```

In `LibraryView`, after `const [pending, setPending] = useState(false);`, add:

```tsx
  const filterPane = usePaneWidth(FILTER_PANE);
```

In the return block, replace:

```tsx
    <FilterPanel filter={filter} facets={facets} error={facetError} busy={facetsPending}
      onToggle={(field, value) => setFilter((current) => toggleFilterValue(current, field, value))} />
```

with:

```tsx
    <div className="pane-wrap" style={{ width: filterPane.width }}>
      <FilterPanel filter={filter} facets={facets} error={facetError} busy={facetsPending}
        onToggle={(field, value) => setFilter((current) => toggleFilterValue(current, field, value))} />
      <ResizeHandle label="Resize filters" side="end" {...filterPane.handleProps} />
    </div>
```

- [ ] **Step 4: Wrap the detail panel**

In `ui/src/views/AssetPanel.tsx`, add imports:

```tsx
import { ResizeHandle } from "../components/ResizeHandle";
import { DETAIL_PANE, usePaneWidth } from "../layout";
```

At the top of the `AssetPanel` body, add:

```tsx
  const pane = usePaneWidth(DETAIL_PANE);
```

Wrap the returned `<aside className="panel" aria-label="Image details"> … </aside>` so the return reads:

```tsx
  return (
    <div className="pane-wrap" style={{ width: pane.width }}>
      <ResizeHandle label="Resize details" side="start" {...pane.handleProps} />
      <aside className="panel" aria-label="Image details">
        {/* existing panel content, unchanged */}
      </aside>
    </div>
  );
```

(Keep the existing children of `<aside>` exactly as they are; only the wrapper and handle are new. Place the hook call before any early return in the component so hook order stays stable.)

- [ ] **Step 5: Update pane CSS**

In `ui/src/styles.css`, replace:

```css
.panel { width: 380px; flex-shrink: 0; overflow: auto; background: var(--surface); border-left: 1px solid var(--line); padding: 16px 18px; }
```

with:

```css
.panel { flex: 1; min-width: 0; overflow: auto; background: var(--surface); border-left: 1px solid var(--line); padding: 16px 18px; }
```

Replace:

```css
.filter-panel { width: 230px; flex: none; overflow: auto; padding: 24px 14px; border-right: 1px solid var(--line); background: var(--surface); }
```

with:

```css
.filter-panel { flex: 1; min-width: 0; overflow: auto; padding: 24px 14px; border-right: 1px solid var(--line); background: var(--surface); }
```

Replace:

```css
@media (max-width: 850px) { .filter-panel { width: 180px; } .group-header { flex-direction: column; } }
```

with:

```css
@media (max-width: 850px) { .group-header { flex-direction: column; } }
```

- [ ] **Step 6: Run tests and gates**

Run: `pnpm test && pnpm lint && pnpm typecheck`
Expected: all PASS.

- [ ] **Step 7: Manual layout check**

Run `pnpm dev`, open `http://localhost:1420` in a browser (Tauri APIs fail outside the app, so only layout is meaningful; alternatively run the app with `pnpm tauri dev` on Windows). Drag the filter and detail handles to their maximums, shrink the window to ~1000 px wide: the grid must stay visible because each pane caps at `40vw`. Confirm the handle highlights on hover and focus in both light and dark themes.

- [ ] **Step 8: Commit**

```bash
git add src/views/LibraryView.tsx src/views/AssetPanel.tsx src/App.test.tsx src/styles.css
git commit -m "feat(ui): resize the library filter and detail panes"
```

---

### Task 4: Thumbnail size slider

**Files:**
- Modify: `ui/src/components/AssetGrid.tsx` (constants, props, column math, virtualizer, scroller style)
- Modify: `ui/src/views/LibraryView.tsx` (search bar slider, `AssetGrid` prop)
- Modify: `ui/src/styles.css` (`.tile`, `.tile-image`; append `.tile-size`)
- Modify: `ui/src/App.test.tsx`, `ui/src/views/ActivitySettings.test.tsx`, `ui/src/views/FoldersStorage.test.tsx` (virtualizer mock)
- Test: `ui/src/components/AssetGrid.test.tsx`, `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: `TILE_SIZE` from `../layout`; `usePersistentNumber` from `../usePersistentState`.
- Produces: `AssetGridProps.tileSize?: number` (default `TILE_SIZE.fallback`); `.grid-scroller` carries `--tile` inline; slider named "Thumbnail size".

- [ ] **Step 1: Add `measure` to every virtualizer mock**

In `ui/src/App.test.tsx`, `ui/src/views/ActivitySettings.test.tsx`, and `ui/src/views/FoldersStorage.test.tsx`, find the `vi.mock("@tanstack/react-virtual", …)` block and add `measure: () => undefined,` to the returned object, e.g. in `App.test.tsx`:

```tsx
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 230,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ key: index, index, start: index * 230 })),
    measure: () => undefined,
  }),
}));
```

- [ ] **Step 2: Write the failing grid test**

Create `ui/src/components/AssetGrid.test.tsx`:

```tsx
import { render } from "@testing-library/react";

import type { AssetTileDto } from "../bindings/AssetTileDto";
import { AssetGrid } from "./AssetGrid";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: () => Promise.reject(new Error("unused")),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 230,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ key: index, index, start: index * 230 })),
    measure: () => undefined,
  }),
}));

// Report a 1000 px wide scroller as soon as it is observed.
globalThis.ResizeObserver = class {
  callback: ResizeObserverCallback;
  constructor(callback: ResizeObserverCallback) { this.callback = callback; }
  observe() { this.callback([{ contentRect: { width: 1000 } } as ResizeObserverEntry], this as unknown as ResizeObserver); }
  unobserve() {}
  disconnect() {}
};

const assets: AssetTileDto[] = Array.from({ length: 12 }, (_, index) => ({
  id: `a${index}`, name: `IMG_${index}.CR2`, displayPath: `IMG_${index}.CR2`, fileCopies: 1,
  online: true, preview: "failed", orphaned: false,
}));

const columns = (tileSize?: number) => {
  const { container, unmount } = render(<AssetGrid assets={assets} hasMore={false}
    loadMore={() => undefined} onOpen={() => undefined} {...(tileSize === undefined ? {} : { tileSize })} />);
  const count = container.querySelector(".grid-row")?.children.length;
  const tile = (container.querySelector(".grid-scroller") as HTMLElement).style.getPropertyValue("--tile");
  unmount();
  return { count, tile };
};

it("fits as many tiles per row as the tile size allows", () => {
  expect(columns()).toEqual({ count: 5, tile: "188px" });
  expect(columns(120)).toEqual({ count: 7, tile: "120px" });
  expect(columns(320)).toEqual({ count: 3, tile: "320px" });
});
```

(Math: `floor((1000 + 8) / (size + 8))` gives 5, 7, 3.)

- [ ] **Step 3: Write the failing slider test**

Append to `ui/src/App.test.tsx`:

```tsx
it("resizes thumbnails from the Library and remembers the size", async () => {
  localStorage.setItem("mochi.layout.tileSize", "200");
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const slider = screen.getByRole("slider", { name: "Thumbnail size" });
  expect((slider as HTMLInputElement).value).toBe("200");
  fireEvent.change(slider, { target: { value: "240" } });
  expect((document.querySelector(".grid-scroller") as HTMLElement).style.getPropertyValue("--tile")).toBe("240px");
  expect(localStorage.getItem("mochi.layout.tileSize")).toBe("240");
});
```

- [ ] **Step 4: Run to verify failure**

Run: `pnpm test src/components/AssetGrid.test.tsx src/App.test.tsx`
Expected: grid test FAILS (`tile` is `""`, and counts use the constant); slider test FAILS (no slider).

- [ ] **Step 5: Implement `tileSize` in `AssetGrid`**

In `ui/src/components/AssetGrid.tsx`:

Change the React import to include `CSSProperties`, and add the layout import:

```tsx
import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";

import { imageUrl } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import { TILE_SIZE } from "../layout";
```

Replace the constants:

```tsx
const TILE = 188;
const GAP = 8;
```

with:

```tsx
const GAP = 8;
/** Caption row height under each tile image. */
const CAPTION = 34;
```

Add to `AssetGridProps`:

```tsx
  /** Tile width and image height in CSS pixels. */
  tileSize?: number;
```

Destructure it with a default in the component signature:

```tsx
export function AssetGrid({ assets, hasMore, loadMore, activeId, onOpen, selectedIds,
  onToggleSelect, empty, resetKey, tileSize = TILE_SIZE.fallback }: AssetGridProps) {
```

Replace the column calculation:

```tsx
  const columns = Math.max(1, Math.floor((width + GAP) / (tileSize + GAP)));
```

Replace `estimateSize: () => TILE + 34 + GAP,` with:

```tsx
    estimateSize: () => tileSize + CAPTION + GAP,
```

After the `virtualizer` declaration, add:

```tsx
  // Row heights are estimates cached by the virtualizer; drop them when tiles change size.
  useEffect(() => { virtualizer.measure(); }, [tileSize, virtualizer]);
```

Change the scroller element to:

```tsx
    <div className="grid-scroller" ref={scroller} style={{ "--tile": `${tileSize}px` } as CSSProperties}>
```

- [ ] **Step 6: Add the slider to the Library**

In `ui/src/views/LibraryView.tsx`, extend the layout import and add the hook import:

```tsx
import { FILTER_PANE, TILE_SIZE, usePaneWidth } from "../layout";
import { usePersistentNumber } from "../usePersistentState";
```

After `const filterPane = usePaneWidth(FILTER_PANE);`, add:

```tsx
  const [tileSize, , setTileSize] = usePersistentNumber(TILE_SIZE.key, TILE_SIZE.fallback, TILE_SIZE.min, TILE_SIZE.max);
```

In the search bar, immediately before the `{assets.length > 0 && <button className="select-loaded" …` expression, insert:

```tsx
        <label className="tile-size" title="Thumbnail size">
          <input type="range" aria-label="Thumbnail size" min={TILE_SIZE.min} max={TILE_SIZE.max}
            step={TILE_SIZE.step} value={tileSize} onChange={(event) => setTileSize(Number(event.target.value))} />
        </label>
```

Pass the size to the grid: in `<AssetGrid assets={assets} … resetKey={filter}` add `tileSize={tileSize}`.

- [ ] **Step 7: Update tile CSS**

In `ui/src/styles.css`, replace:

```css
.tile { width: 188px; position: relative; padding: 0; background: var(--surface); border: 1px solid var(--line); border-radius: var(--radius); overflow: hidden; text-align: left; }
```

with:

```css
.tile { width: var(--tile, 188px); position: relative; padding: 0; background: var(--surface); border: 1px solid var(--line); border-radius: var(--radius); overflow: hidden; text-align: left; }
```

Replace:

```css
.tile-image { height: 188px; display: flex; align-items: center; justify-content: center; background: var(--image-bg); }
```

with:

```css
.tile-image { height: var(--tile, 188px); display: flex; align-items: center; justify-content: center; background: var(--image-bg); }
```

Append:

```css
.tile-size { display: inline-flex; align-items: center; flex: none; }
.tile-size input { width: 110px; accent-color: var(--accent); }
```

- [ ] **Step 8: Run tests and gates**

Run: `pnpm test && pnpm lint && pnpm typecheck`
Expected: all PASS. If `react-hooks/exhaustive-deps` or the React Compiler rule flags the `measure` effect, keep `[tileSize, virtualizer]` as deps; the file already disables `react-hooks/incompatible-library` for the virtualizer.

- [ ] **Step 9: Commit**

```bash
git add src/components/AssetGrid.tsx src/components/AssetGrid.test.tsx src/views/LibraryView.tsx src/App.test.tsx src/views/ActivitySettings.test.tsx src/views/FoldersStorage.test.tsx src/styles.css
git commit -m "feat(ui): adjust library thumbnail size"
```

---

### Task 5: Record the decision and update docs

**Files:**
- Create: `docs/decisions/0014-layout-preferences.md`
- Modify: `docs/implementation-plan.md` (§7.3, first paragraph)
- Modify: `docs/superpowers/specs/2026-09-26-resizable-layout-design.md` (Scope and Components)

- [ ] **Step 1: Write the ADR**

Create `docs/decisions/0014-layout-preferences.md`:

```markdown
# ADR 0014: Layout preferences

Status: accepted.

## Context

Fixed pane widths (nav 200 px, filters 230 px, details 380 px) and fixed 188 px tiles did not fit wide or narrow screens. The owner asked for a resizable sidebar and better usability.

## Decision

- The nav sidebar, Library filter pane, and image detail pane are resizable with an accessible splitter (`role="separator"`, pointer drag, arrow keys, Home/End, Enter or double-click to reset). The nav collapses to a 56 px icon rail.
- The Library has a thumbnail size slider, 120–320 px. Thumbnails are generated at 320 px (`THUMBNAIL_MAX_EDGE`), so larger tiles would upscale.
- Widths, collapse state, and tile size are per-machine presentation state stored in `localStorage` under `mochi.layout.*`, not in the SQLite `settings` table. Values are validated and clamped; unavailable storage falls back to defaults.
- The detail pane shares one stored width between Library and Groups because both use the same component.

## Consequences

- No Rust, Tauri command, or migration changes.
- Clearing WebView storage resets the layout; nothing else depends on it.
- Panes cap at 40 % of the window width so the grid stays visible.
```

- [ ] **Step 2: Update the implementation plan**

In `docs/implementation-plan.md` §7.3, replace the first paragraph:

```markdown
Navigation is a sidebar with Library, Groups, Folders, and Activity; **Settings** is pinned at the bottom. The UI offers System, Light, and Dark themes; the choice is stored in `settings` and every color comes from theme tokens with WCAG AA contrast in both themes (ADR 0008).
```

with:

```markdown
Navigation is a sidebar with Library, Groups, Folders, and Activity; **Settings** is pinned at the bottom. The UI offers System, Light, and Dark themes; the choice is stored in `settings` and every color comes from theme tokens with WCAG AA contrast in both themes (ADR 0008). The sidebar, filter pane, and detail pane are resizable, the sidebar collapses to an icon rail, and the Library has a thumbnail size control; these per-machine layout preferences live in WebView storage (ADR 0014).
```

- [ ] **Step 3: Align the spec with the plan's deviations**

In `docs/superpowers/specs/2026-09-26-resizable-layout-design.md`:

- Change `Status: approved design, pending spec review.` to `Status: approved.`
- In "Out of scope", replace `- Resizing panes in Groups, Folders, Activity, or Settings.` with `- Resizing panes in Folders, Activity, or Settings. (The detail pane is resizable in Groups too, since Groups reuses the same panel.)`
- In "Library panes", replace `The panel width state lives in \`LibraryView\` so it survives opening a different asset.` with `The panel width hook lives in \`AssetPanel\`; switching assets keeps the width because it is stored on every commit.`
- In "Thumbnail size", replace `` `onChange` updates state, `onPointerUp`/`onKeyUp`/`onBlur` commit. `` with `` `onChange` commits (at most 26 distinct values, so storage writes stay cheap). ``
- In "`ui/src/usePersistentState.ts`", replace `` `usePersistentNumber(key, fallback, min, max)` and `usePersistentBoolean(key, fallback)` return `[value, set, commit]`: `` with `` `usePersistentNumber(key, fallback, min, max)` returns `[value, set, commit]` and `usePersistentBoolean(key, fallback)` returns `[value, commit]`: ``

- [ ] **Step 4: Final gates**

Run from `ui/`: `pnpm lint && pnpm typecheck && pnpm test && pnpm build`
Expected: all PASS.

- [ ] **Step 5: Commit**

```bash
git add ../docs/decisions/0014-layout-preferences.md ../docs/implementation-plan.md ../docs/superpowers/specs/2026-09-26-resizable-layout-design.md
git commit -m "docs: record resizable layout and thumbnail size decisions"
```
