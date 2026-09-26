import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { imageUrl } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";

const TILE = 188;
const GAP = 8;

/** `shiftKey` extends a range from the anchor; the checkbox and Ctrl/Cmd toggle one photo. */
export type SelectModifiers = { shiftKey: boolean };

export type AssetGridProps = {
  assets: AssetTileDto[];
  hasMore: boolean;
  loadMore: () => void;
  activeId?: string | null;
  onOpen: (id: string) => void;
  selectedIds?: ReadonlySet<string>;
  onToggleSelect?: ((id: string, modifiers: SelectModifiers) => void) | undefined;
  empty?: ReactNode;
  resetKey?: unknown;
};

function Tile({ asset, active, selected, showSelection, onOpen, onToggleSelect }: {
  asset: AssetTileDto;
  active: boolean;
  selected: boolean;
  showSelection: boolean;
  onOpen: (id: string) => void;
  onToggleSelect?: ((id: string, modifiers: SelectModifiers) => void) | undefined;
}) {
  const className = ["tile", active && "selected", selected && "checked"].filter(Boolean).join(" ");
  return (
    <div className={className} title={asset.displayPath}
      onClick={(event) => {
        if (event.target instanceof HTMLInputElement) return;
        if (onToggleSelect && (event.shiftKey || event.ctrlKey || event.metaKey)) {
          onToggleSelect(asset.id, { shiftKey: event.shiftKey });
        } else onOpen(asset.id);
      }}>
      {onToggleSelect && (
        <input className={showSelection ? "tile-check visible" : "tile-check"}
          type="checkbox" aria-label={`Select ${asset.name}`} checked={selected}
          onChange={() => undefined}
          onClick={(event) => onToggleSelect(asset.id, { shiftKey: event.shiftKey })} />
      )}
      <button type="button" className="tile-open">
        <div className="tile-image">
          {asset.preview === "ready" ? (
            <img src={imageUrl("thumb", asset.id)} alt="" loading="lazy" decoding="async" />
          ) : (
            <span className="tile-placeholder">{asset.preview === "failed" ? "No preview" : "…"}</span>
          )}
        </div>
        <div className="tile-caption">
          <span className="tile-name">{asset.name}</span>
          {asset.fileCopies > 1 && <span className="badge">×{asset.fileCopies}</span>}
          {asset.orphaned ? <span className="badge offline" title="The original folder is no longer available">orphaned</span>
            : !asset.online && <span className="badge offline">offline</span>}
        </div>
      </button>
    </div>
  );
}

export function AssetGrid({ assets, hasMore, loadMore, activeId, onOpen, selectedIds,
  onToggleSelect, empty, resetKey }: AssetGridProps) {
  const scroller = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);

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

  const columns = Math.max(1, Math.floor((width + GAP) / (TILE + GAP)));
  const rows = useMemo(() => {
    const result: AssetTileDto[][] = [];
    for (let index = 0; index < assets.length; index += columns) result.push(assets.slice(index, index + columns));
    return result;
  }, [assets, columns]);

  // The virtualizer returns fresh functions each render, so the React
  // Compiler skips this component; that is expected.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => TILE + 34 + GAP,
    overscan: 4,
  });
  const items = virtualizer.getVirtualItems();
  const lastIndex = items.at(-1)?.index ?? -1;
  useEffect(() => {
    if (hasMore && lastIndex >= rows.length - 3) loadMore();
  }, [hasMore, lastIndex, rows.length, loadMore]);

  return (
    <div className="grid-scroller" ref={scroller}>
      {assets.length === 0 ? empty : (
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {items.map((row) => (
            <div key={row.key} className="grid-row"
              style={{ transform: `translateY(${row.start}px)`, gap: GAP }}>
              {rows[row.index]?.map((asset) => (
                <Tile key={asset.id} asset={asset} active={asset.id === activeId}
                  selected={selectedIds?.has(asset.id) ?? false}
                  showSelection={(selectedIds?.size ?? 0) > 0}
                  onOpen={onOpen} onToggleSelect={onToggleSelect} />
              ))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
