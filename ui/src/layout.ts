import type { ResizeHandleProps } from "./components/ResizeHandle";
import { usePersistentNumber } from "./usePersistentState";

/** A resizable pane's stored width: storage key, default, and bounds in CSS pixels. */
export type Pane = { key: string; fallback: number; min: number; max: number };

export const NAV_PANE: Pane = { key: "loupe.layout.navWidth", fallback: 200, min: 160, max: 320 };
export const FILTER_PANE: Pane = { key: "loupe.layout.filterWidth", fallback: 230, min: 180, max: 400 };
export const DETAIL_PANE: Pane = { key: "loupe.layout.panelWidth", fallback: 380, min: 300, max: 640 };
/** Thumbnails are generated at 320 px (THUMBNAIL_MAX_EDGE), so tiles stop there. */
export const TILE_SIZE = { key: "loupe.layout.tileSize", fallback: 188, min: 120, max: 320, step: 8 } as const;
export const NAV_COLLAPSED_KEY = "loupe.layout.navCollapsed";
export const NAV_RAIL_WIDTH = 56;

export type PaneHandleProps = Pick<ResizeHandleProps, "value" | "min" | "max" | "defaultValue" | "onChange" | "onCommit">;

export function usePaneWidth(pane: Pane): { width: number; handleProps: PaneHandleProps } {
  const [width, set, commit] = usePersistentNumber(pane.key, pane.fallback, pane.min, pane.max);
  return {
    width,
    handleProps: { value: width, min: pane.min, max: pane.max, defaultValue: pane.fallback, onChange: set, onCommit: commit },
  };
}
