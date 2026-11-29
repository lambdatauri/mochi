import { useCallback, useEffect, useMemo, useState } from "react";

import { api, errorMessage, onScenePackProgress } from "../api";
import type { ScenePackDto } from "../bindings/ScenePackDto";
import { DownloadProgress, type DownloadSource, useDownload } from "../components/AiDownload";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatBytes, formatDuration, plural } from "../format";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    downloadTitle: "Set up scene tags",
    downloadIntro: "Mochi will download the scene model and ONNX Runtime, check each against its expected checksum, and " +
      "test them on this computer. Your photos are never uploaded.",
    title: "Scene tags",
    intro: "Tags such as milky way, aurora, fireworks, or bird for every image, computed on this computer's " +
      "processor. New images are tagged as they are added, and Analyze tags the images you choose. Turning " +
      "them off hides them and stops tagging new images.",
    pack: "Scene pack",
    notSetUp: "Not set up",
    needsAttention: "Needs attention",
    starting: "Starting…",
    ready: "Ready",
    queued: (count: number) => `${plural(count, "image")} queued`,
    tags: (tags: string) => `Tags: ${tags}.`,
    results: (count: number) => `${plural(count, "image")} tagged`,
    unavailable: "Not available for this system yet.",
    missing: (count: number) => `${plural(count, "image")} not yet`,
    onDisk: (size: string) => `${size} on disk`,
    updating: (count: number) => `Updating tags on ${plural(count, "image")}…`,
    downloadAndSetUp: "Download and set up…",
    showTags: "Show scene tags",
    on: "On",
    toggleTags: (enabled: boolean, count: number) => `${enabled ? "Showing" : "Hiding"} scene tags on ${plural(count, "image")}…`,
    run: "Run on existing images",
    removePrompt: "Remove…",
    runTitle: "Tag existing images",
    runIntro: (count: number, duration: string) =>
      `${plural(count, "image")} will be tagged in the background, which takes about ${duration} on this computer. You can pause or cancel it with analysis in Activity.`,
    start: (count: number) => `Tag ${plural(count, "image")}`,
    runQueued: (count: number) => `${plural(count, "image")} queued for scene tags.`,
    removeTitle: "Remove scene tags",
    removeIntro: (count: number) =>
      `Removes the scene pack's files and its tags from ${plural(count, "image")}. Tags you added or removed yourself stay as they are. You can set it up again later.`,
    cancel: "Cancel",
    remove: "Remove",
    removed: "The scene pack was removed.",
  },
  es: {
    downloadTitle: "Configurar etiquetas de escena",
    downloadIntro: "Mochi descargará el modelo de escenas y ONNX Runtime, comprobará sus sumas de verificación y los " +
      "probará en este equipo. Tus fotos nunca se suben.",
    title: "Etiquetas de escena",
    intro: "Genera etiquetas como milky way, aurora, fireworks o bird para cada imagen en el procesador de este " +
      "equipo. Las imágenes nuevas se etiquetan al agregarlas. Usa Analizar para etiquetar las imágenes que " +
      "elijas. Si desactivas las etiquetas, se ocultan y las imágenes nuevas dejan de etiquetarse.",
    pack: "Paquete de escenas",
    notSetUp: "Sin configurar",
    needsAttention: "Requiere atención",
    starting: "Iniciando…",
    ready: "Listo",
    queued: (count: number) => `${plural(count, "imagen", "imágenes")} en cola`,
    tags: (tags: string) => `Etiquetas: ${tags}.`,
    results: (count: number) => `${plural(count, "imagen etiquetada", "imágenes etiquetadas")}`,
    unavailable: "Todavía no está disponible para este sistema.",
    missing: (count: number) => `${plural(count, "imagen pendiente", "imágenes pendientes")}`,
    onDisk: (size: string) => `${size} en disco`,
    updating: (count: number) => `Actualizando etiquetas en ${plural(count, "imagen", "imágenes")}…`,
    downloadAndSetUp: "Descargar y configurar…",
    showTags: "Mostrar etiquetas de escena",
    on: "Activado",
    toggleTags: (enabled: boolean, count: number) => `${enabled ? "Mostrando" : "Ocultando"} etiquetas de escena en ${plural(count, "imagen", "imágenes")}…`,
    run: "Ejecutar en imágenes existentes",
    removePrompt: "Quitar…",
    runTitle: "Etiquetar imágenes existentes",
    runIntro: (count: number, duration: string) =>
      `Mochi etiquetará ${plural(count, "imagen", "imágenes")} en segundo plano. Tomará aproximadamente ${duration} en este equipo. Puedes pausar o cancelar el proceso junto con el análisis en Actividad.`,
    start: (count: number) => `Etiquetar ${plural(count, "imagen", "imágenes")}`,
    runQueued: (count: number) => `${plural(count, "imagen", "imágenes")} en cola para etiquetar escenas.`,
    removeTitle: "Quitar etiquetas de escena",
    removeIntro: (count: number) =>
      `Se quitarán los archivos del paquete y las etiquetas de escena de ${plural(count, "imagen", "imágenes")}. Se conservarán tus cambios a las etiquetas. Puedes volver a configurar el paquete más adelante.`,
    cancel: "Cancelar",
    remove: "Quitar",
    removed: "Se quitó el paquete de escenas.",
  },
});

/** How often counts refresh while images are being tagged or updated. */
const REFRESH_MS = 2000;

type Confirm = "run" | "remove" | null;

/** The scene pack (plan §6.7): tags such as milky way or fireworks for every
 * image, computed on this computer. All rules live in Rust. */
export function ScenePackSection() {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [pack, setPack] = useState<ScenePackDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<Confirm>(null);

  const refresh = useCallback(() => {
    api.scenePack().then((loaded) => { setPack(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  const source = useMemo<DownloadSource>(() => ({
    title: t.downloadTitle,
    intro: t.downloadIntro,
    allOrNothing: true,
    plan: api.scenePackPlan,
    status: api.scenePackInstallStatus,
    start: api.startScenePackInstall,
    cancel: api.cancelScenePackInstall,
    onProgress: onScenePackProgress,
  }), [t]);
  const download = useDownload(source, refresh);

  useEffect(() => { refresh(); }, [refresh]);
  // Refresh while images are being tagged or their tags rebuilt.
  const working = (pack?.pending ?? 0) > 0 || (pack?.updating ?? 0) > 0;
  useEffect(() => {
    if (!working) return undefined;
    const timer = window.setInterval(refresh, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [working, refresh]);

  const act = async (action: () => Promise<string | null>) => {
    setBusy(true);
    try {
      const message = await action();
      if (message !== null) showToast({ message });
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(false);
      setConfirm(null);
      refresh();
    }
  };

  const installing = download.status?.running === true;

  return (
    <section className="settings-section" aria-labelledby="scene-title">
      <h2 id="scene-title">{t.title}</h2>
      <p className="muted">{t.intro}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {pack !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>{t.pack}</strong>
            <span className="status-pill">{statusText(pack, t)}</span>
            {pack.pending > 0 && <span className="status-pill">{t.queued(pack.pending)}</span>}
          </div>
          <p className="muted small">{t.tags(pack.tags.join(", "))}</p>
          {pack.installed && <p className="muted small">
            {t.results(pack.embedded)}
            {pack.missing > 0 && ` · ${t.missing(pack.missing)}`}
            {pack.diskBytes > 0 && ` · ${t.onDisk(formatBytes(pack.diskBytes))}`}.
          </p>}
          {pack.updating > 0 && <p className="muted small" role="status">
            {t.updating(pack.updating)}</p>}
          {pack.problem !== null && <p className="form-error small" role="alert">{pack.problem}</p>}
          {!pack.available && <p className="muted small">{t.unavailable}</p>}
          <DownloadProgress status={download.status} onCancel={api.cancelScenePackInstall} />
        </div>
        <div className="card-actions">
          {pack.available && !pack.installed && <button type="button" className="primary"
            disabled={installing || busy} onClick={() => download.review()}>{t.downloadAndSetUp}</button>}
          {pack.installed && <label className="toggle-field">
            <input type="checkbox" checked={pack.enabled} disabled={busy} aria-label={t.showTags}
              onChange={(event) => { const enabled = event.target.checked;
                void act(async () => {
                  await api.setScenePackEnabled(enabled);
                  // Tags change as each image is rebuilt, which takes a moment.
                  return pack.embedded === 0 ? null
                    : t.toggleTags(enabled, pack.embedded);
                }); }} />
            {t.on}
          </label>}
          {pack.active && pack.missing > 0 && <button type="button" disabled={busy}
            onClick={() => setConfirm("run")}>{t.run}</button>}
          {pack.installed && <button type="button" disabled={busy || installing}
            onClick={() => setConfirm("remove")}>{t.removePrompt}</button>}
        </div>
      </div></div>}
      {confirm === "run" && pack !== null && <Dialog title={t.runTitle} onClose={() => setConfirm(null)}>
        <p>
          {t.runIntro(pack.missing, formatDuration(pack.estimatedSeconds))}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void act(async () =>
            t.runQueued(await api.runScenePack()))}>{t.start(pack.missing)}</button>
        </div>
      </Dialog>}
      {confirm === "remove" && pack !== null && <Dialog title={t.removeTitle} onClose={() => setConfirm(null)}>
        <p>
          {t.removeIntro(pack.embedded)}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(async () => {
            await api.removeScenePack();
            return t.removed;
          })}>{t.remove}</button>
        </div>
      </Dialog>}
      {download.dialog}
    </section>
  );
}

/** The pack's state; whether its tags are shown is the On switch's job. */
function statusText(pack: ScenePackDto, t: typeof messages.en): string {
  if (!pack.installed) return t.notSetUp;
  if (pack.problem !== null) return t.needsAttention;
  if (!pack.active) return t.starting;
  return t.ready;
}
