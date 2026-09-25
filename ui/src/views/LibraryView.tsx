import { useEffect, useState } from "react";

import type { DashboardDto } from "../bindings/DashboardDto";
import { AssetGrid } from "../components/AssetGrid";
import { plural } from "../format";
import { useLibrary } from "../useLibrary";
import { AssetPanel } from "./AssetPanel";

export function LibraryView({ dashboard }: { dashboard: DashboardDto | null }) {
  const [searchText, setSearchText] = useState("");
  const [query, setQuery] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setQuery(searchText.trim()), 250);
    return () => clearTimeout(timer);
  }, [searchText]);
  const { assets, hasMore, loadMore, loading, error } = useLibrary(dashboard, query);
  const [selected, setSelected] = useState<string | null>(null);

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
          <input type="search" aria-label="Search library"
            placeholder="Search descriptions, tags, categories, names, folders"
            value={searchText} onChange={(event) => setSearchText(event.target.value)} />
        </div>
        {error !== null && <p className="notice" role="alert">{error}</p>}
        <AssetGrid assets={assets} hasMore={hasMore} loadMore={loadMore}
          activeId={selected} onOpen={setSelected} resetKey={query}
          empty={<p className="muted">
            {loading ? "Loading…" : error !== null ? "Images could not be loaded."
              : query ? "No images match your search."
              : "No images yet. Add a folder to start indexing."}
          </p>} />
      </div>
      {selected !== null && (
        <AssetPanel assetId={selected} version={dashboard} onClose={() => setSelected(null)} />
      )}
    </div>
  );
}
