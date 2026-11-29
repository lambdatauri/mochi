import { useEffect, useState } from "react";

import { api, errorMessage, imageUrl } from "../api";
import type { CursorDto } from "../bindings/CursorDto";
import type { DuplicateImageDto } from "../bindings/DuplicateImageDto";
import type { DuplicateSummaryDto } from "../bindings/DuplicateSummaryDto";
import { formatBytes, plural } from "../format";
import { AssetPanel } from "./AssetPanel";
import { activeLanguage, defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    title: "Duplicates",
    loading: "Finding duplicates…",
    emptyTitle: "No duplicates",
    emptyHint: "Every photo is stored once.",
    noPreview: "No preview",
    hardLink: " · hard link, no extra space",
    availability: { offline: "offline", missing: "missing" },
    loadMore: "Load more",
    intro: "Photos with identical content stored in more than one place. Mochi keeps one preview and " +
      "analysis for them and never deletes files; remove copies you do not need in your file manager, " +
      "then rescan the folder.",
    summary: (summary: DuplicateSummaryDto) => [
      plural(summary.images, "image"), plural(summary.extraCopies, "extra copy", "extra copies"),
      `${formatBytes(summary.extraBytes)} in extra copies`,
    ].join(" · "),
    showDetails: (name: string) => `Show details of ${name}`,
    copyDetails: (n: number, size: string) => ` · ${plural(n, "copy", "copies")} · ${size} each`,
  },
  es: {
    title: "Duplicados",
    loading: "Buscando duplicados…",
    emptyTitle: "No hay duplicados",
    emptyHint: "Solo hay una copia de cada foto.",
    noPreview: "Sin vista previa",
    hardLink: " · enlace duro, sin espacio adicional",
    availability: { offline: "sin conexión", missing: "archivo no encontrado" },
    loadMore: "Cargar más",
    intro: "Fotos con contenido idéntico guardadas en más de un lugar. Mochi conserva una sola vista previa " +
      "y un solo análisis y nunca elimina archivos. Quita las copias que no necesites con tu administrador " +
      "de archivos y vuelve a escanear la carpeta.",
    summary: (summary: DuplicateSummaryDto) => [
      plural(summary.images, "imagen", "imágenes"),
      plural(summary.extraCopies, "copia adicional", "copias adicionales"),
      `${formatBytes(summary.extraBytes)} en copias adicionales`,
    ].join(" · "),
    showDetails: (name: string) => `Mostrar detalles de ${name}`,
    copyDetails: (n: number, size: string) => ` · ${plural(n, "copia")} · ${size} por copia`,
  },
});

/** "2 images · 2 extra copies · 98 MB in extra copies" */
export function duplicateSummaryText(summary: DuplicateSummaryDto): string {
  return messages[activeLanguage()].summary(summary);
}

export function DuplicatesView({ version }: { version: unknown }) {
  const t = useMessages(messages);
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
      <h1>{t.title}</h1>
      <p className="muted">{t.intro}</p>
      {summary && summary.images > 0 && <p><strong>{duplicateSummaryText(summary)}</strong></p>}
      {error && <p role="alert" className="notice">{error}</p>}
      {loading ? <p className="muted">{t.loading}</p> : images.length === 0 ?
        <div className="empty"><h2>{t.emptyTitle}</h2><p>{t.emptyHint}</p></div> :
        <ul className="duplicate-list">{images.map((image) => <li key={image.asset.id}
          className={image.asset.id === activeId ? "duplicate active" : "duplicate"}>
          <button type="button" className="duplicate-thumb" aria-label={t.showDetails(image.asset.name)}
            onClick={() => setActiveId(image.asset.id)}>
            {image.asset.preview === "ready"
              ? <img src={imageUrl("thumb", image.asset.id)} alt="" /> : <span className="muted">{t.noPreview}</span>}
          </button>
          <div className="duplicate-body">
            <strong>{image.asset.name}</strong>
            <span className="muted">{t.copyDetails(image.locations.length, formatBytes(image.byteLength))}</span>
            <ul className="locations">{image.locations.map((location) =>
              <li key={`${location.sourcePath}/${location.relativePath}`}>
                <div className="location-path">{location.relativePath}</div>
                <div className="muted">{location.sourcePath}
                  {location.availability !== "online" && ` · ${t.availability[location.availability]}`}
                  {location.hardLink && t.hardLink}</div>
              </li>)}</ul>
          </div>
        </li>)}</ul>}
      {next && <button type="button" disabled={loadingMore} onClick={() => void loadMore()}>{t.loadMore}</button>}
    </section>
    {activeId && <AssetPanel assetId={activeId} version={version} onClose={() => setActiveId(null)}
      navigation={{ ids: images.map((image) => image.asset.id), total: summary?.images ?? null,
        hasMore: next !== null, loadMore: () => void loadMore(), onOpen: setActiveId }} />}
  </div>;
}
