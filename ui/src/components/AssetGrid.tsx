import { useVirtualizer } from "@tanstack/react-virtual";
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type MouseEvent,
  type PointerEvent as ReactPointerEvent, type ReactNode } from "react";

import { imageUrl } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import { TILE_SIZE } from "../layout";
import { marqueeSelection, rectFrom, tilesInRect, type Point, type Rect } from "../marquee";
import { ContextMenu, type ContextMenuItem } from "./ContextMenu";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    noPreview: "No preview",
    orphanedTitle: "The original folder is no longer available",
    orphaned: "orphaned",
    offline: "offline",
    select: (name: string) => `Select ${name}`,
  },
  es: {
    noPreview: "Sin vista previa",
    orphanedTitle: "La carpeta original ya no está disponible",
    orphaned: "huérfana",
    offline: "sin conexión",
    select: (name: string) => `Seleccionar ${name}`,
  },
});

const GAP = 8;
/** Caption row height under each tile image. */
const CAPTION = 34;
/** Pointer travel, in CSS pixels, before a press becomes a marquee drag. */
const DRAG_THRESHOLD = 4;
/** Distance from the scroller's top or bottom edge that scrolls during a drag. */
const AUTOSCROLL_EDGE = 40;
const AUTOSCROLL_SPEED = 18;

/** `shiftKey` extends a range from the anchor; the checkbox and Ctrl/Cmd toggle one photo. */
export type SelectModifiers = { shiftKey: boolean };

export type AssetGridProps = {
  assets: AssetTileDto[];
  /**
   * Every matching image, loaded or not. Sizing the scroll range to it keeps
   * the scrollbar thumb steady while later pages load.
   */
  total?: number | null;
  hasMore: boolean;
  loadMore: () => void;
  /** Told the first and last loaded-tile index on screen whenever they change. */
  onVisibleRange?: ((first: number, last: number) => void) | undefined;
  activeId?: string | null;
  onOpen: (id: string) => void;
  selectedIds?: ReadonlySet<string>;
  onToggleSelect?: ((id: string, modifiers: SelectModifiers) => void) | undefined;
  /**
   * Told the new selection while a marquee is dragged across the grid; Shift
   * at the start of the drag adds to the existing selection. Without it the
   * grid has no marquee.
   */
  onMarqueeSelect?: ((selected: ReadonlySet<string>) => void) | undefined;
  empty?: ReactNode;
  resetKey?: unknown;
  /** Tile width and image height in CSS pixels. */
  tileSize?: number;
  /** Items of a tile's right-click menu; without it the tile has none. */
  contextMenu?: ((asset: AssetTileDto) => ContextMenuItem[]) | undefined;
};

type OpenMenu = { x: number; y: number; items: ContextMenuItem[] };

type Drag = {
  start: Point;
  base: ReadonlySet<string>;
  additive: boolean;
  active: boolean;
  client: Point;
  frame: number;
  last: Rect | null;
  cleanup: () => void;
};

function Tile({ asset, active, selected, showSelection, onOpen, onToggleSelect, onContextMenu }: {
  asset: AssetTileDto;
  active: boolean;
  selected: boolean;
  showSelection: boolean;
  onOpen: (id: string) => void;
  onToggleSelect?: ((id: string, modifiers: SelectModifiers) => void) | undefined;
  onContextMenu?: ((asset: AssetTileDto, event: MouseEvent<HTMLDivElement>) => void) | undefined;
}) {
  const className = ["tile", active && "selected", selected && "checked"].filter(Boolean).join(" ");
  const t = useMessages(messages);
  return (
    <div className={className} title={asset.displayPath}
      onContextMenu={onContextMenu && ((event) => onContextMenu(asset, event))}
      onClick={(event) => {
        if (event.target instanceof HTMLInputElement) return;
        if (onToggleSelect && (event.shiftKey || event.ctrlKey || event.metaKey)) {
          onToggleSelect(asset.id, { shiftKey: event.shiftKey });
        } else onOpen(asset.id);
      }}>
      {onToggleSelect && (
        <input className={showSelection ? "tile-check visible" : "tile-check"}
          type="checkbox" aria-label={t.select(asset.name)} checked={selected}
          onChange={() => undefined}
          onClick={(event) => onToggleSelect(asset.id, { shiftKey: event.shiftKey })} />
      )}
      <button type="button" className="tile-open">
        <div className="tile-image">
          {asset.preview === "ready" ? (
            <img src={imageUrl("thumb", asset.id)} alt="" loading="lazy" decoding="async" draggable={false} />
          ) : (
            <span className="tile-placeholder">{asset.preview === "failed" ? t.noPreview : "…"}</span>
          )}
        </div>
        <div className="tile-caption">
          <span className="tile-name">{asset.name}</span>
          {asset.fileCopies > 1 && <span className="badge">×{asset.fileCopies}</span>}
          {asset.orphaned ? <span className="badge offline" title={t.orphanedTitle}>{t.orphaned}</span>
            : !asset.online && <span className="badge offline">{t.offline}</span>}
        </div>
      </button>
    </div>
  );
}

export function AssetGrid({ assets, total, hasMore, loadMore, onVisibleRange, activeId, onOpen, selectedIds,
  onToggleSelect, onMarqueeSelect, empty, resetKey, tileSize = TILE_SIZE.fallback, contextMenu }: AssetGridProps) {
  const scroller = useRef<HTMLDivElement>(null);
  const [band, setBand] = useState<Rect | null>(null);
  const drag = useRef<Drag | null>(null);
  const [width, setWidth] = useState(0);
  const [menu, setMenu] = useState<OpenMenu | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const openMenu = contextMenu && ((asset: AssetTileDto, event: MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    // The keyboard's menu key reports no pointer position; open at the tile.
    const tile = event.currentTarget.getBoundingClientRect();
    const fromKeyboard = event.clientX === 0 && event.clientY === 0;
    setMenu({
      x: fromKeyboard ? tile.left + tile.width / 2 : event.clientX,
      y: fromKeyboard ? tile.top + tile.height / 2 : event.clientY,
      items: contextMenu(asset),
    });
  });

  useEffect(() => {
    if (scroller.current !== null) scroller.current.scrollTop = 0;
  }, [resetKey]);

  useEffect(() => {
    const element = scroller.current;
    if (element === null) return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry?.contentRect.width ?? 0));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const columns = Math.max(1, Math.floor((width + GAP) / (tileSize + GAP)));
  const rows = useMemo(() => {
    const result: AssetTileDto[][] = [];
    for (let index = 0; index < assets.length; index += columns) result.push(assets.slice(index, index + columns));
    return result;
  }, [assets, columns]);
  // Rows past the loaded ones are placeholders until their page arrives. Once
  // paging ends, the loaded tiles are the truth even if the count drifted.
  const rowCount = hasMore ? Math.max(rows.length, Math.ceil((total ?? 0) / columns)) : rows.length;

  // The virtualizer returns fresh functions each render, so the React
  // Compiler skips this component; that is expected.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scroller.current,
    estimateSize: () => tileSize + CAPTION + GAP,
    overscan: 4,
  });
  // Row heights are estimates cached by the virtualizer; drop them when tiles change size.
  useEffect(() => { virtualizer.measure(); }, [tileSize, virtualizer]);
  const items = virtualizer.getVirtualItems();
  // A jump into placeholders pages forward one page at a time until the
  // visible rows are loaded, since pages are keyset rather than offset.
  const lastIndex = items.at(-1)?.index ?? -1;
  useEffect(() => {
    if (hasMore && lastIndex >= rows.length - 3) loadMore();
  }, [hasMore, lastIndex, rows.length, loadMore]);
  // Marquee handlers run outside render and read the latest layout from here.
  const latest = useRef({ assets, columns, tileSize, selectedIds, onMarqueeSelect });
  useEffect(() => {
    latest.current = { assets, columns, tileSize, selectedIds, onMarqueeSelect };
  });
  useEffect(() => () => drag.current?.cleanup(), []);

  const startMarquee = (event: ReactPointerEvent<HTMLDivElement>) => {
    const element = scroller.current;
    if (!onMarqueeSelect || element === null || event.button !== 0 || drag.current !== null) return;
    if (event.target instanceof HTMLElement && event.target.closest("input, .context-menu")) return;
    const bounds = element.getBoundingClientRect();
    // Presses on the scrollbar scroll rather than select.
    if (event.clientX >= bounds.left + element.clientWidth || event.clientY >= bounds.top + element.clientHeight) return;
    const toContent = (client: Point): Point => {
      const box = element.getBoundingClientRect();
      return { x: client.x - box.left + element.scrollLeft, y: client.y - box.top + element.scrollTop };
    };
    const update = (state: Drag) => {
      const rect = rectFrom(state.start, toContent(state.client));
      const last = state.last;
      if (last && last.left === rect.left && last.top === rect.top && last.right === rect.right
        && last.bottom === rect.bottom) return;
      state.last = rect;
      const now = latest.current;
      const hits = tilesInRect(rect, { columns: now.columns, tileWidth: now.tileSize,
        tileHeight: now.tileSize + CAPTION, gap: GAP, count: now.assets.length });
      const ids = hits.flatMap((index) => now.assets[index]?.id ?? []);
      now.onMarqueeSelect?.(marqueeSelection(state.base, ids, state.additive));
      setBand(rect);
    };
    const tick = () => {
      const state = drag.current;
      if (state === null || !state.active) return;
      const box = element.getBoundingClientRect();
      if (state.client.y < box.top + AUTOSCROLL_EDGE) element.scrollTop -= AUTOSCROLL_SPEED;
      else if (state.client.y > box.bottom - AUTOSCROLL_EDGE) element.scrollTop += AUTOSCROLL_SPEED;
      update(state);
      state.frame = requestAnimationFrame(tick);
    };
    const move = (moved: PointerEvent) => {
      const state = drag.current;
      if (state === null) return;
      state.client = { x: moved.clientX, y: moved.clientY };
      if (!state.active) {
        const origin = toContent(state.client);
        if (Math.hypot(origin.x - state.start.x, origin.y - state.start.y) < DRAG_THRESHOLD) return;
        state.active = true;
        window.getSelection()?.removeAllRanges();
        state.frame = requestAnimationFrame(tick);
      }
      update(state);
    };
    const end = () => {
      const state = drag.current;
      if (state === null) return;
      state.cleanup();
      if (!state.active) return;
      // The click that ends a drag must not open the tile under the pointer.
      const swallow = (click: globalThis.MouseEvent) => { click.stopPropagation(); click.preventDefault(); };
      window.addEventListener("click", swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
    };
    const cleanup = () => {
      const state = drag.current;
      if (state !== null) cancelAnimationFrame(state.frame);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      drag.current = null;
      setBand(null);
    };
    const client = { x: event.clientX, y: event.clientY };
    drag.current = { start: toContent(client), base: new Set(latest.current.selectedIds ?? []),
      additive: event.shiftKey, active: false, client, frame: 0, last: null, cleanup };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };

  const firstIndex = items[0]?.index ?? 0;
  useEffect(() => {
    if (lastIndex >= 0) onVisibleRange?.(firstIndex * columns, (lastIndex + 1) * columns - 1);
  }, [firstIndex, lastIndex, columns, onVisibleRange]);

  return (
    <div className={band ? "grid-scroller marquee-active" : "grid-scroller"} ref={scroller}
      style={{ "--tile": `${tileSize}px` } as CSSProperties} onPointerDown={startMarquee}>
      {assets.length === 0 ? empty : (
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {items.map((row) => (
            <div key={row.key} className="grid-row"
              style={{ transform: `translateY(${row.start}px)`, gap: GAP }}>
              {rows[row.index]?.map((asset) => (
                <Tile key={asset.id} asset={asset} active={asset.id === activeId}
                  selected={selectedIds?.has(asset.id) ?? false}
                  showSelection={(selectedIds?.size ?? 0) > 0}
                  onOpen={onOpen} onToggleSelect={onToggleSelect} onContextMenu={openMenu} />
              )) ?? Array.from({ length: Math.min(columns, (total ?? 0) - row.index * columns) },
                (_, index) => (
                  <div key={index} className="tile placeholder" aria-hidden="true">
                    <div className="tile-image" />
                    <div className="tile-caption"><span className="tile-name">{"\u00a0"}</span></div>
                  </div>
                ))}
            </div>
          ))}
          {band && <div className="marquee" aria-hidden="true" style={{ left: band.left, top: band.top,
            width: band.right - band.left, height: band.bottom - band.top }} />}
        </div>
      )}
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={closeMenu} />}
    </div>
  );
}
