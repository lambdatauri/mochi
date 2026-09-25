import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState } from "react";

import { imageUrl } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import type { DashboardDto } from "../bindings/DashboardDto";
import { plural } from "../format";
import { useLibrary } from "../useLibrary";
import { AssetPanel } from "./AssetPanel";

const TILE = 188;
const GAP = 8;

function Tile({
  asset,
  selected,
  onSelect,
}: {
  asset: AssetTileDto;
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      className={selected ? "tile selected" : "tile"}
      onClick={onSelect}
      title={asset.displayPath}
    >
      <div className="tile-image">
        {asset.preview === "ready" ? (
          <img src={imageUrl("thumb", asset.id)} alt="" loading="lazy" decoding="async" />
        ) : (
          <span className="tile-placeholder">
            {asset.preview === "failed" ? "No preview" : "…"}
          </span>
        )}
      </div>
      <div className="tile-caption">
        <span className="tile-name">{asset.name}</span>
        {asset.fileCopies > 1 && <span className="badge">×{asset.fileCopies}</span>}
        {!asset.online && <span className="badge offline">offline</span>}
      </div>
    </button>
  );
}

export function LibraryView({ dashboard }: { dashboard: DashboardDto | null }) {
  const [searchText, setSearchText] = useState("");
  const [query, setQuery] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setQuery(searchText.trim()), 250);
    return () => clearTimeout(timer);
  }, [searchText]);
  const { assets, hasMore, loadMore, loading, error } = useLibrary(dashboard, query);
  const [selected, setSelected] = useState<string | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);

  useEffect(() => {
    if (scroller.current !== null) scroller.current.scrollTop = 0;
  }, [query]);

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
    for (let index = 0; index < assets.length; index += columns) {
      result.push(assets.slice(index, index + columns));
    }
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
    <div className="library">
      <div className="library-main">
        <header className="page-header">
          <h1>Library</h1>
          {dashboard !== null && (
            <span className="muted">
              {plural(dashboard.uniqueImages, "image")} · {plural(dashboard.duplicateCopies, "duplicate")}
            </span>
          )}
        </header>
        <div className="search-bar">
          <input
            type="search"
            aria-label="Search library"
            placeholder="Search descriptions, tags, categories, names, folders"
            value={searchText}
            onChange={(event) => setSearchText(event.target.value)}
          />
        </div>
        {error !== null && <p className="notice" role="alert">{error}</p>}
        <div className="grid-scroller" ref={scroller}>
          {assets.length === 0 ? (
            <p className="muted">
              {loading
                ? "Loading…"
                : error !== null
                  ? "Images could not be loaded."
                  : query
                    ? "No images match your search."
                    : "No images yet. Add a folder to start indexing."}
            </p>
          ) : (
            <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
              {items.map((row) => (
                <div
                  key={row.key}
                  className="grid-row"
                  style={{ transform: `translateY(${row.start}px)`, gap: GAP }}
                >
                  {rows[row.index]?.map((asset) => (
                    <Tile
                      key={asset.id}
                      asset={asset}
                      selected={asset.id === selected}
                      onSelect={() => setSelected(asset.id)}
                    />
                  ))}
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
      {selected !== null && (
        <AssetPanel assetId={selected} version={dashboard} onClose={() => setSelected(null)} />
      )}
    </div>
  );
}
