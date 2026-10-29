import { useEffect, useState } from "react";

import { api, errorMessage, imageUrl } from "../api";
import type { CursorDto } from "../bindings/CursorDto";
import type { DuplicateImageDto } from "../bindings/DuplicateImageDto";
import type { DuplicateSummaryDto } from "../bindings/DuplicateSummaryDto";
import { formatBytes, plural } from "../format";
import { AssetPanel } from "./AssetPanel";

/** "2 images · 2 extra copies · 98 MB in extra copies" */
export function duplicateSummaryText(summary: DuplicateSummaryDto): string {
  return [plural(summary.images, "image"), plural(summary.extraCopies, "extra copy", "extra copies"),
    `${formatBytes(summary.extraBytes)} in extra copies`].join(" · ");
}

export function DuplicatesView({ version }: { version: unknown }) {
  const [images, setImages] = useState<DuplicateImageDto[]>([]);
  const [summary, setSummary] = useState<DuplicateSummaryDto | null>(null);
  const [next, setNext] = useState<CursorDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);

  // Reload when the library changes, such as after a rescan removes a copy.
  useEffect(() => {
    let current = true;
    void api.duplicates(null).then((page) => {
      if (!current) return;
      setImages(page.images); setNext(page.next); setSummary(page.summary); setError(null);
    }).catch((reason: unknown) => { if (current) setError(errorMessage(reason)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [version]);

  const loadMore = async () => {
    if (!next) return;
    setLoadingMore(true);
    try {
      const page = await api.duplicates(next);
      setImages((current) => [...current, ...page.images]); setNext(page.next);
    } catch (reason) { setError(errorMessage(reason)); }
    finally { setLoadingMore(false); }
  };

  return <div className="library group-detail">
    <section className="library-main duplicates-page">
      <h1>Duplicates</h1>
      <p className="muted">Photos with identical content stored in more than one place. Mochi keeps one
        preview and analysis for them and never deletes files; remove copies you do not need in your
        file manager, then rescan the folder.</p>
      {summary && summary.images > 0 && <p><strong>{duplicateSummaryText(summary)}</strong></p>}
      {error && <p role="alert" className="notice">{error}</p>}
      {loading ? <p className="muted">Finding duplicates…</p> : images.length === 0 ?
        <div className="empty"><h2>No duplicates</h2><p>Every photo is stored once.</p></div> :
        <ul className="duplicate-list">{images.map((image) => <li key={image.asset.id}
          className={image.asset.id === activeId ? "duplicate active" : "duplicate"}>
          <button type="button" className="duplicate-thumb" aria-label={`Show details of ${image.asset.name}`}
            onClick={() => setActiveId(image.asset.id)}>
            {image.asset.preview === "ready"
              ? <img src={imageUrl("thumb", image.asset.id)} alt="" /> : <span className="muted">No preview</span>}
          </button>
          <div className="duplicate-body">
            <strong>{image.asset.name}</strong>
            <span className="muted"> · {plural(image.locations.length, "copy", "copies")} · {formatBytes(image.byteLength)} each</span>
            <ul className="locations">{image.locations.map((location) =>
              <li key={`${location.sourcePath}/${location.relativePath}`}>
                <div className="location-path">{location.relativePath}</div>
                <div className="muted">{location.sourcePath}
                  {location.availability !== "online" && ` · ${location.availability}`}
                  {location.hardLink && " · hard link, no extra space"}</div>
              </li>)}</ul>
          </div>
        </li>)}</ul>}
      {next && <button type="button" disabled={loadingMore} onClick={() => void loadMore()}>Load more</button>}
    </section>
    {activeId && <AssetPanel assetId={activeId} version={version} onClose={() => setActiveId(null)}
      navigation={{ ids: images.map((image) => image.asset.id), total: summary?.images ?? null,
        hasMore: next !== null, loadMore: () => void loadMore(), onOpen: setActiveId }} />}
  </div>;
}
