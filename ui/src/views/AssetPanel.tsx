import { useEffect, useState } from "react";

import { api, errorMessage, imageUrl } from "../api";
import type { AssetDetailDto } from "../bindings/AssetDetailDto";
import type { TagOriginDto } from "../bindings/TagOriginDto";
import { ImageViewer, type ViewerNavigation } from "../components/ImageViewer";
import { ResizeHandle } from "../components/ResizeHandle";
import {
  formatAperture,
  formatBytes,
  formatCaptureTime,
  formatFocalLength,
  formatShutter,
} from "../format";
import { DETAIL_PANE, usePaneWidth } from "../layout";

function Row({ label, value }: { label: string; value: string | null | undefined }) {
  if (value === null || value === undefined || value === "") return null;
  return (
    <>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </>
  );
}

const PREVIEW_ERRORS: Record<string, string> = {
  unsupported: "This file format is not supported yet.",
  corrupt: "The file appears to be damaged.",
  io: "The file could not be read.",
  tooLarge: "The file is too large to preview.",
};

const ORIGIN_LABELS: Record<TagOriginDto, string> = {
  ai: "AI",
  user: "You",
  lightroom: "Lightroom",
};

function Annotations({ asset }: { asset: AssetDetailDto }) {
  return (
    <section className="annotations" aria-label="Description and tags">
      {asset.description !== null && (
        <p className="description">
          {asset.description}{" "}
          <span className="origin-badge">{asset.descriptionEdited ? "Edited" : "AI"}</span>
        </p>
      )}
      <h3>Tags</h3>
      {asset.tags.length === 0 ? (
        <p className="muted">{asset.description === null ? "Not analyzed yet." : "No tags."}</p>
      ) : (
        <ul className="tag-chips" aria-label="Tags">
          {asset.tags.map((tag) => (
            <li key={tag.display} className="tag-chip">
              {tag.display}
              {tag.origins.map((origin) => (
                <span key={origin} className="origin-badge">{ORIGIN_LABELS[origin]}</span>
              ))}
            </li>
          ))}
        </ul>
      )}
      {asset.categories.length > 0 && (
        <>
          <h3>Categories</h3>
          <ul className="tag-chips" aria-label="Categories">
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
      <ResizeHandle label="Resize details" side="start" {...pane.handleProps} />
      <aside className="panel" aria-label="Image details">
        <div className="panel-header">
          <h2>Details</h2>
          <button type="button" onClick={onClose} aria-label="Close details">
            ×
          </button>
        </div>
        {error !== null && <p className="notice">{error}</p>}
        {asset !== null && (
          <>
            <div className="panel-image">
              {preview?.ready === true ? (
                <button type="button" className="panel-image-open" aria-label="Open full window"
                  onClick={() => setViewing(true)}>
                  <img src={imageUrl("preview", asset.id)} alt="Preview" />
                </button>
              ) : (
                <span className="muted">
                  {preview === null
                    ? "Preview pending…"
                    : (PREVIEW_ERRORS[preview.errorKind ?? ""] ?? "Preview unavailable.")}
                </span>
              )}
            </div>
            <Annotations asset={asset} />
            <dl className="facts">
              <Row label="Camera" value={camera} />
              <Row label="Lens" value={metadata?.lens} />
              <Row label="Captured" value={formatCaptureTime(metadata?.capturedAt ?? null)} />
              <Row label="Exposure" value={formatShutter(metadata?.shutterSeconds ?? null)} />
              <Row label="Aperture" value={formatAperture(metadata?.aperture ?? null)} />
              <Row label="Focal length" value={formatFocalLength(metadata?.focalLengthMm ?? null)} />
              <Row label="ISO" value={metadata?.iso ? String(Math.round(metadata.iso)) : null} />
              <Row
                label="Sensor"
                value={metadata ? `${metadata.rawWidth} × ${metadata.rawHeight}` : null}
              />
              <Row label="Size" value={formatBytes(asset.byteLength)} />
            </dl>
            {asset.orphaned && (
              <p className="notice warn-notice">
                Orphaned: the folder this image came from is no longer in Mochi. Its record is kept
                and reconnects if the same file is indexed again.
                {asset.locations.length === 0 && asset.displayPath !== "" && <> Last known as{" "}
                  <span className="location-path">{asset.displayPath}</span>.</>}
              </p>
            )}
            {asset.locations.length > 0 &&
              <h3>{asset.locations.length === 1 ? "Location" : `${asset.locations.length} locations`}</h3>}
            <ul className="locations">
              {asset.locations.map((location) => (
                <li key={`${location.sourcePath}/${location.relativePath}`}>
                  <div className="location-path">{location.relativePath}</div>
                  <div className="muted">
                    {location.sourcePath}
                    {location.availability !== "online" && ` · ${location.availability}`}
                  </div>
                </li>
              ))}
            </ul>
            <p className="hash" title="BLAKE3 of the complete original file">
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
