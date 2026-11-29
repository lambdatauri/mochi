import { useEffect, useState, type ReactNode } from "react";

import { api, errorMessage, imageUrl } from "../api";
import type { AssetDetailDto } from "../bindings/AssetDetailDto";
import type { TagOriginDto } from "../bindings/TagOriginDto";
import { ImageViewer, type ViewerNavigation } from "../components/ImageViewer";
import { ResizeHandle } from "../components/ResizeHandle";
import {
  formatAperture,
  formatBytes,
  formatCaptureTime,
  formatCount,
  formatFocalLength,
  formatShutter,
} from "../format";
import { DETAIL_PANE, usePaneWidth } from "../layout";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    annotations: "Description and tags",
    edited: "Edited",
    ai: "AI",
    tags: "Tags",
    notAnalyzed: "Not analyzed yet.",
    noTags: "No tags.",
    categories: "Categories",
    resize: "Resize details",
    imageDetails: "Image details",
    details: "Details",
    close: "Close details",
    fullWindow: "Open full window",
    preview: "Preview",
    pending: "Preview pending…",
    unavailable: "Preview unavailable.",
    camera: "Camera",
    lens: "Lens",
    captured: "Captured",
    exposure: "Exposure",
    aperture: "Aperture",
    focalLength: "Focal length",
    sensor: "Sensor",
    size: "Size",
    hash: "BLAKE3 of the complete original file",
    previewErrors: {
      unsupported: "This file format is not supported yet.",
      corrupt: "The file appears to be damaged.",
      io: "The file could not be read.",
      tooLarge: "The file is too large to preview.",
    } as Record<string, string>,
    origins: { ai: "AI", user: "You", lightroom: "Lightroom" } satisfies Record<TagOriginDto, string>,
    availability: { offline: "offline", missing: "missing" },
    locations: (count: number) => count === 1 ? "Location" : `${formatCount(count)} locations`,
    lastKnown: (path: ReactNode) => <> Last known as {path}.</>,
    orphanNotice: "Orphaned: the folder this image came from is no longer in Mochi. "
      + "Its record is kept and reconnects if the same file is indexed again.",
  },
  es: {
    annotations: "Descripción y etiquetas",
    edited: "Editada",
    ai: "IA",
    tags: "Etiquetas",
    notAnalyzed: "Aún sin analizar.",
    noTags: "Sin etiquetas.",
    categories: "Categorías",
    resize: "Cambiar tamaño de los detalles",
    imageDetails: "Detalles de la imagen",
    details: "Detalles",
    close: "Cerrar detalles",
    fullWindow: "Abrir en ventana completa",
    preview: "Vista previa",
    pending: "Vista previa pendiente…",
    unavailable: "Vista previa no disponible.",
    camera: "Cámara",
    lens: "Lente",
    captured: "Captura",
    exposure: "Exposición",
    aperture: "Apertura",
    focalLength: "Distancia focal",
    sensor: "Sensor",
    size: "Tamaño",
    hash: "BLAKE3 del archivo original completo",
    previewErrors: {
      unsupported: "Este formato de archivo aún no es compatible.",
      corrupt: "El archivo parece estar dañado.",
      io: "No se pudo leer el archivo.",
      tooLarge: "El archivo es demasiado grande para mostrar una vista previa.",
    },
    origins: { ai: "IA", user: "Tú", lightroom: "Lightroom" },
    availability: { offline: "sin conexión", missing: "no se encuentra" },
    locations: (count: number) => count === 1 ? "Ubicación" : `${formatCount(count)} ubicaciones`,
    lastKnown: (path: ReactNode) => <> Última ruta conocida: {path}.</>,
    orphanNotice: "Imagen huérfana: su carpeta original ya no está en Mochi. "
      + "Se conserva su registro y se volverá a vincular si se indexa el mismo archivo.",
  },
});

function Row({ label, value }: { label: string; value: string | null | undefined }) {
  if (value === null || value === undefined || value === "") return null;
  return (
    <>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </>
  );
}

function Annotations({ asset }: { asset: AssetDetailDto }) {
  const t = useMessages(messages);
  return (
    <section className="annotations" aria-label={t.annotations}>
      {asset.description !== null && (
        <p className="description">
          {asset.description}{" "}
          <span className="origin-badge">{asset.descriptionEdited ? t.edited : t.ai}</span>
        </p>
      )}
      <h3>{t.tags}</h3>
      {asset.tags.length === 0 ? (
        <p className="muted">{asset.description === null ? t.notAnalyzed : t.noTags}</p>
      ) : (
        <ul className="tag-chips" aria-label={t.tags}>
          {asset.tags.map((tag) => (
            <li key={tag.display} className="tag-chip">
              {tag.display}
              {tag.origins.map((origin) => (
                <span key={origin} className="origin-badge">{t.origins[origin]}</span>
              ))}
            </li>
          ))}
        </ul>
      )}
      {asset.categories.length > 0 && (
        <>
          <h3>{t.categories}</h3>
          <ul className="tag-chips" aria-label={t.categories}>
            {asset.categories.map((category) => (
              <li key={category} className="tag-chip">{category}</li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

/** The last path segment, whichever separator the platform uses. */
function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function AssetPanel({
  assetId,
  version,
  onClose,
  navigation,
}: {
  assetId: string;
  version: unknown;
  onClose: () => void;
  /** The view's images, for moving between them in the full-window viewer. */
  navigation?: ViewerNavigation | undefined;
}) {
  const pane = usePaneWidth(DETAIL_PANE);
  const t = useMessages(messages);
  const [asset, setAsset] = useState<AssetDetailDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [viewing, setViewing] = useState(false);

  useEffect(() => {
    let active = true;
    api.asset(assetId).then(
      (value) => active && setAsset(value),
      (reason: unknown) => active && setError(errorMessage(reason)),
    );
    return () => {
      active = false;
    };
  }, [assetId, version]);

  const metadata = asset?.metadata ?? null;
  const camera = [metadata?.make, metadata?.model].filter(Boolean).join(" ");
  const preview = asset?.preview ?? null;

  return (
    <div className="pane-wrap" style={{ width: pane.width }}>
      <ResizeHandle label={t.resize} side="start" {...pane.handleProps} />
      <aside className="panel" aria-label={t.imageDetails}>
        <div className="panel-header">
          <h2>{t.details}</h2>
          <button type="button" onClick={onClose} aria-label={t.close}>
            ×
          </button>
        </div>
        {error !== null && <p className="notice">{error}</p>}
        {asset !== null && (
          <>
            <div className="panel-image">
              {preview?.ready === true ? (
                <button type="button" className="panel-image-open" aria-label={t.fullWindow}
                  onClick={() => setViewing(true)}>
                  <img src={imageUrl("preview", asset.id)} alt={t.preview} />
                </button>
              ) : (
                <span className="muted">
                  {preview === null
                    ? t.pending
                    : (t.previewErrors[preview.errorKind ?? ""] ?? t.unavailable)}
                </span>
              )}
            </div>
            <Annotations asset={asset} />
            <dl className="facts">
              <Row label={t.camera} value={camera} />
              <Row label={t.lens} value={metadata?.lens} />
              <Row label={t.captured} value={formatCaptureTime(metadata?.capturedAt ?? null)} />
              <Row label={t.exposure} value={formatShutter(metadata?.shutterSeconds ?? null)} />
              <Row label={t.aperture} value={formatAperture(metadata?.aperture ?? null)} />
              <Row label={t.focalLength} value={formatFocalLength(metadata?.focalLengthMm ?? null)} />
              <Row label="ISO" value={metadata?.iso ? String(Math.round(metadata.iso)) : null} />
              <Row
                label={t.sensor}
                value={metadata ? `${metadata.rawWidth} × ${metadata.rawHeight}` : null}
              />
              <Row label={t.size} value={formatBytes(asset.byteLength)} />
            </dl>
            {asset.orphaned && (
              <p className="notice warn-notice">
                {t.orphanNotice}
                {asset.locations.length === 0 && asset.displayPath !== "" &&
                  t.lastKnown(<span className="location-path">{asset.displayPath}</span>)}
              </p>
            )}
            {asset.locations.length > 0 &&
              <h3>{t.locations(asset.locations.length)}</h3>}
            <ul className="locations">
              {asset.locations.map((location) => (
                <li key={`${location.sourcePath}/${location.relativePath}`}>
                  <div className="location-path">{location.relativePath}</div>
                  <div className="muted">
                    {location.sourcePath}
                    {location.availability !== "online" && ` · ${t.availability[location.availability]}`}
                  </div>
                </li>
              ))}
            </ul>
            <p className="hash" title={t.hash}>
              {asset.contentHash}
            </p>
          </>
        )}
      </aside>
      {viewing && <ImageViewer assetId={assetId} navigation={navigation}
        title={asset?.id === assetId ? fileName(asset.displayPath) : null}
        onClose={() => setViewing(false)} />}
    </div>
  );
}
