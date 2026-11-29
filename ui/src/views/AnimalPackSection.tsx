import { useCallback, useEffect, useMemo, useState } from "react";

import { api, errorMessage, onAnimalPackProgress } from "../api";
import type { AnimalPackDto } from "../bindings/AnimalPackDto";
import { DownloadProgress, type DownloadSource, useDownload } from "../components/AiDownload";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatBytes, formatDuration, plural } from "../format";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    downloadTitle: "Set up animal names",
    downloadIntro: "Mochi will download the animal detector, the species model, and the species list, check each against " +
      "its expected checksum, and test them on this computer. Your photos are never uploaded.",
    title: "Animal names",
    intro: "Finds animals in the images scene tags mark as likely and names them, such as “canada goose” or, when " +
      "unsure, “deer” or “bird”. Computed on this computer's processor; new images are named as they are " +
      "tagged.",
    pack: "Animal pack",
    notSetUp: "Not set up",
    needsAttention: "Needs attention",
    starting: "Starting…",
    ready: "Ready",
    queued: (count: number) => `${plural(count, "image")} queued`,
    needsScene: "Set up scene tags first; the animal pack builds on them.",
    downloadSize: (size: string) => `Downloads ${size}.`,
    results: (count: number, checked: number) => `${plural(count, "image")} with animals of ${plural(checked, "image")} checked`,
    missing: (count: number) => `${plural(count, "image")} not yet`,
    onDisk: (size: string) => `${size} on disk`,
    updating: (count: number) => `Updating tags on ${plural(count, "image")}…`,
    downloadAndSetUp: "Download and set up…",
    showTags: "Show animal names",
    on: "On",
    toggleTags: (enabled: boolean, count: number) => `${enabled ? "Showing" : "Hiding"} animal names on ${plural(count, "image")}…`,
    run: "Run on existing images",
    removePrompt: "Remove…",
    runTitle: "Name animals in existing images",
    runUnknown: (count: number) =>
      `Mochi will pick the likely animal images among ${plural(count, "scene-tagged image")} and look at them in the background.`,
    runIntro: (count: number, duration: string) =>
      `${plural(count, "likely animal image")} will be looked at in the background, which takes about ${duration} on this computer.`,
    pauseHint: "You can pause or cancel it with analysis in Activity.",
    start: "Start",
    runQueued: (count: number) => `${plural(count, "image")} queued for animal names.`,
    removeTitle: "Remove animal names",
    removeIntro: (count: number) =>
      `Removes the animal pack's files and its names from ${plural(count, "image")}. Tags you added or removed yourself stay as they are. You can set it up again later.`,
    cancel: "Cancel",
    remove: "Remove",
    removed: "The animal pack was removed.",
  },
  es: {
    downloadTitle: "Configurar nombres de animales",
    downloadIntro: "Mochi descargará el detector de animales, el modelo de especies y la lista de especies, comprobará sus " +
      "sumas de verificación y los probará en este equipo. Tus fotos nunca se suben.",
    title: "Nombres de animales",
    intro: "Identifica animales en imágenes donde las etiquetas de escena indican que podría haberlos. Usa nombres " +
      "como «canada goose» o, si hay dudas, «deer» o «bird». El procesador de este equipo identifica animales " +
      "en las imágenes nuevas a medida que se etiquetan.",
    pack: "Paquete de animales",
    notSetUp: "Sin configurar",
    needsAttention: "Requiere atención",
    starting: "Iniciando…",
    ready: "Listo",
    queued: (count: number) => `${plural(count, "imagen", "imágenes")} en cola`,
    needsScene: "Configura primero las etiquetas de escena. El paquete de animales las necesita.",
    downloadSize: (size: string) => `Se descargarán ${size}.`,
    results: (count: number, checked: number) =>
      `${plural(count, "imagen", "imágenes")} con animales de ${plural(checked, "imagen revisada", "imágenes revisadas")}`,
    missing: (count: number) => `${plural(count, "imagen pendiente", "imágenes pendientes")}`,
    onDisk: (size: string) => `${size} en disco`,
    updating: (count: number) => `Actualizando etiquetas en ${plural(count, "imagen", "imágenes")}…`,
    downloadAndSetUp: "Descargar y configurar…",
    showTags: "Mostrar nombres de animales",
    on: "Activado",
    toggleTags: (enabled: boolean, count: number) => `${enabled ? "Mostrando" : "Ocultando"} nombres de animales en ${plural(count, "imagen", "imágenes")}…`,
    run: "Ejecutar en imágenes existentes",
    removePrompt: "Quitar…",
    runTitle: "Identificar animales en imágenes existentes",
    runUnknown: (count: number) =>
      `De ${plural(count, "imagen con etiquetas de escena", "imágenes con etiquetas de escena")}, Mochi elegirá las que podrían tener animales y las revisará en segundo plano.`,
    runIntro: (count: number, duration: string) =>
      `Mochi revisará ${plural(count, "imagen", "imágenes")} con posibles animales en segundo plano. Tomará aproximadamente ${duration} en este equipo.`,
    pauseHint: "Puedes pausar o cancelar el proceso junto con el análisis en Actividad.",
    start: "Iniciar",
    runQueued: (count: number) => `${plural(count, "imagen", "imágenes")} en cola para identificar animales.`,
    removeTitle: "Quitar nombres de animales",
    removeIntro: (count: number) =>
      `Se quitarán los archivos del paquete y los nombres de animales de ${plural(count, "imagen", "imágenes")}. Se conservarán tus cambios a las etiquetas. Puedes volver a configurar el paquete más adelante.`,
    cancel: "Cancelar",
    remove: "Quitar",
    removed: "Se quitó el paquete de animales.",
  },
});

/** How often counts refresh while images are being looked at or updated. */
const REFRESH_MS = 2000;

type Confirm = "run" | "remove" | null;

/** The animal pack (plan §6.7): finds animals in images scene tags mark as
 * likely and names their species. All rules live in Rust. */
export function AnimalPackSection() {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [pack, setPack] = useState<AnimalPackDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<Confirm>(null);

  const refresh = useCallback(() => {
    api.animalPack().then((loaded) => { setPack(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  const source = useMemo<DownloadSource>(() => ({
    title: t.downloadTitle,
    intro: t.downloadIntro,
    allOrNothing: true,
    plan: api.animalPackPlan,
    status: api.animalPackInstallStatus,
    start: api.startAnimalPackInstall,
    cancel: api.cancelAnimalPackInstall,
    onProgress: onAnimalPackProgress,
  }), [t]);
  const download = useDownload(source, refresh);

  useEffect(() => { refresh(); }, [refresh]);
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
    <section className="settings-section" aria-labelledby="animals-title">
      <h2 id="animals-title">{t.title}</h2>
      <p className="muted">{t.intro}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {pack !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>{t.pack}</strong>
            <span className="status-pill">{statusText(pack, t)}</span>
            {pack.pending > 0 && <span className="status-pill">{t.queued(pack.pending)}</span>}
          </div>
          {!pack.sceneReady && <p className="muted small">{t.needsScene}</p>}
          {!pack.installed && pack.sceneReady && <p className="muted small">
            {t.downloadSize(formatBytes(pack.downloadBytes))}</p>}
          {pack.installed && <p className="muted small">
            {t.results(pack.withAnimals, pack.detected)}
            {pack.missing > 0 && ` · ${t.missing(pack.missing)}`}
            {pack.diskBytes > 0 && ` · ${t.onDisk(formatBytes(pack.diskBytes))}`}.
          </p>}
          {pack.updating > 0 && <p className="muted small" role="status">
            {t.updating(pack.updating)}</p>}
          {pack.problem !== null && <p className="form-error small" role="alert">{pack.problem}</p>}
          <DownloadProgress status={download.status} onCancel={api.cancelAnimalPackInstall} />
        </div>
        <div className="card-actions">
          {pack.sceneReady && !pack.installed && <button type="button" className="primary"
            disabled={installing || busy} onClick={() => download.review()}>{t.downloadAndSetUp}</button>}
          {pack.installed && <label className="toggle-field">
            <input type="checkbox" checked={pack.enabled} disabled={busy} aria-label={t.showTags}
              onChange={(event) => { const enabled = event.target.checked;
                void act(async () => {
                  await api.setAnimalPackEnabled(enabled);
                  return pack.detected === 0 ? null
                    : t.toggleTags(enabled, pack.withAnimals);
                }); }} />
            {t.on}
          </label>}
          {pack.active && (pack.missing > 0 || pack.unknown > 0) && <button type="button" disabled={busy}
            onClick={() => setConfirm("run")}>{t.run}</button>}
          {pack.installed && <button type="button" disabled={busy || installing}
            onClick={() => setConfirm("remove")}>{t.removePrompt}</button>}
        </div>
      </div></div>}
      {confirm === "run" && pack !== null && <Dialog title={t.runTitle} onClose={() => setConfirm(null)}>
        <p>
          {pack.unknown > 0
            ? t.runUnknown(pack.missing + pack.unknown)
            : t.runIntro(pack.missing, formatDuration(pack.estimatedSeconds))}
          {" "}{t.pauseHint}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void act(async () =>
            t.runQueued(await api.runAnimalPack()))}>{t.start}</button>
        </div>
      </Dialog>}
      {confirm === "remove" && pack !== null && <Dialog title={t.removeTitle} onClose={() => setConfirm(null)}>
        <p>
          {t.removeIntro(pack.withAnimals)}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(async () => {
            await api.removeAnimalPack();
            return t.removed;
          })}>{t.remove}</button>
        </div>
      </Dialog>}
      {download.dialog}
    </section>
  );
}

/** The pack's state; whether its names are shown is the On switch's job. */
function statusText(pack: AnimalPackDto, t: typeof messages.en): string {
  if (!pack.installed) return t.notSetUp;
  if (pack.problem !== null) return t.needsAttention;
  if (!pack.active) return t.starting;
  return t.ready;
}
