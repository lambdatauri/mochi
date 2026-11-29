import { useCallback, useEffect, useState, type ReactNode } from "react";

import { api, errorMessage, type SourceRemovalMode } from "../api";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { RelocateOutcomeDto } from "../bindings/RelocateOutcomeDto";
import type { SourceDto } from "../bindings/SourceDto";
import type { SourceRemovalImpactDto } from "../bindings/SourceRemovalImpactDto";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatIndexing, indexingActive, plural } from "../format";
import { activeLanguage, defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    folderMissing: "Folder not found",
    offline: "Offline",
    paused: "Paused",
    pausedBeforeScan: "Paused before scanning",
    scanning: "Scanning…",
    indexingPaused: "Indexing paused",
    removeTitle: "Remove folder from Mochi?",
    removeIntro: "Only Mochi's index changes. Your photos and XMP sidecars on disk are never touched.",
    counting: "Counting what this folder holds…",
    keepRecords: "Keep the indexed records as orphaned files",
    showOrphans: "Show orphaned files",
    deleteIndex: "Delete the folder index",
    cancel: "Cancel",
    removing: "Removing…",
    removeFolder: "Remove folder",
    removeDelete: "Remove and delete index",
    removeKeep: "Remove and keep records",
    locateTitle: "Use this folder anyway?",
    filesUntouched: "Your photos and XMP sidecars on disk are never touched.",
    reattaching: "Re-attaching…",
    useFolder: "Use this folder",
    alreadyAdded: "That folder is already in the library; rescanning it.",
    folders: "Folders",
    add: "Add folder…",
    emptyTitle: "Add your photo folders",
    resume: "Resume",
    pause: "Pause",
    reattach: "Re-attach",
    quickTitle: "Find new, changed, and removed files without reading unchanged ones again",
    quick: "Quick rescan",
    rescanTitle: "Rescan, rereading every file whose file ID cannot be confirmed",
    rescan: "Rescan",
    locate: "Locate folder…",
    remove: "Remove…",
    showLibrary: "Show in Library",
    removed: "Folder removed from Mochi.",
    disk: (label: string | null) => `Disk not connected${label === null ? "" : ` (${label})`}`,
    failed: (n: number) => `${plural(n, "file")} could not be read`,
    files: (n: number) => plural(n, "file"),
    analyzed: (n: number) => plural(n, "analyzed image"),
    edited: (n: number) => `${plural(n, "image")} you edited`,
    grouped: (n: number) => `${plural(n, "image")} in groups`,
    impact: (files: number, only: number, details: string, elsewhere: number) => {
      const also = elsewhere > 0
        ? `, and ${plural(elsewhere, "image")} that also ${elsewhere === 1 ? "has" : "have"} copies in other folders`
          + ` and ${elsewhere === 1 ? "stays" : "stay"} in the Library`
        : "";
      return `${plural(files, "indexed file")}: ${plural(only, "image")} only in this folder${details}${also}.`;
    },
    removalQuestion: (n: number) => `What should happen to the ${plural(n, "image")} only in this folder?`,
    locateDetail: (n: number, path: string) =>
      `None of the ${plural(n, "file")} Mochi checked from ${path} are in this folder. `
      + "If it is the right folder, files that are not found become missing after the next scan.",
    reattached: (path: string) => `${path} re-attached. Rescanning it now.`,
    found: (path: ReactNode) => <>Found at {path}</>,
    progress: (path: string) => `Indexing progress for ${path}`,
    pauseLabel: (path: string, paused: boolean) => `${paused ? "Resume" : "Pause"} indexing ${path}`,
    reattachLabel: (path: string, candidate: string) => `Re-attach ${path} at ${candidate}`,
    quickLabel: (path: string) => `Quick rescan ${path}`,
    rescanLabel: (path: string) => `Rescan ${path}`,
    locateLabel: (path: string) => `Locate ${path}`,
    removeLabel: (path: string) => `Remove ${path}`,
    orphanNotice: (n: number) =>
      `${plural(n, "orphaned image")} ${n === 1 ? "is" : "are"} kept from folders that are no longer available. `
      + "They reconnect when the same files are indexed again.",
    removedOrphans: (n: number) => `Folder removed. ${plural(n, "image")} kept as orphaned files.`,
    keepDetail: (show: ReactNode) => <>Previews, analyses, tags, edits, and group memberships are kept but hidden
      from the Library unless you turn on {show}. If the same file is indexed again from any folder,
      it reconnects with everything intact.</>,
    deleteDetail: "Permanently deletes their previews, AI analyses, your edits and tags, and removes them "
      + "from groups. This cannot be undone; indexing the folder again starts from scratch.",
    emptyIntro: "Mochi indexes RAW and DNG files, and TIFF exports, in the folders you choose. It reads your "
      + "originals but never changes them, and everything stays on this computer.",
    emptyXmp: "Lightroom keywords are read from XMP sidecars. Enable “Automatically write changes into "
      + "XMP” in Lightroom Classic if your keywords live only in the catalog.",
  },
  es: {
    folderMissing: "No se encontró la carpeta",
    offline: "Desconectada",
    paused: "En pausa",
    pausedBeforeScan: "En pausa antes de escanear",
    scanning: "Escaneando…",
    indexingPaused: "Indexación en pausa",
    removeTitle: "¿Quitar la carpeta de Mochi?",
    removeIntro: "Solo cambia el índice de Mochi. Tus fotos y archivos XMP en el disco quedan intactos.",
    counting: "Contando los archivos de esta carpeta…",
    keepRecords: "Conservar los registros indexados como archivos huérfanos",
    showOrphans: "Mostrar archivos huérfanos",
    deleteIndex: "Eliminar el índice de la carpeta",
    cancel: "Cancelar",
    removing: "Quitando…",
    removeFolder: "Quitar carpeta",
    removeDelete: "Quitar y eliminar el índice",
    removeKeep: "Quitar y conservar los registros",
    locateTitle: "¿Usar esta carpeta de todos modos?",
    filesUntouched: "Tus fotos y archivos XMP en el disco quedan intactos.",
    reattaching: "Volviendo a vincular…",
    useFolder: "Usar esta carpeta",
    alreadyAdded: "La carpeta ya está en la biblioteca. Volviendo a escanear.",
    folders: "Carpetas",
    add: "Agregar carpeta…",
    emptyTitle: "Agrega tus carpetas de fotos",
    resume: "Reanudar",
    pause: "Pausar",
    reattach: "Volver a vincular",
    quickTitle: "Detecta archivos nuevos, modificados y eliminados sin volver a leer los que siguen iguales",
    quick: "Escaneo rápido",
    rescanTitle: "Vuelve a escanear y lee de nuevo los archivos cuyo identificador no se pudo confirmar",
    rescan: "Volver a escanear",
    locate: "Localizar carpeta…",
    remove: "Quitar…",
    showLibrary: "Mostrar en la biblioteca",
    removed: "Carpeta quitada de Mochi.",
    disk: (label: string | null) => `Disco desconectado${label === null ? "" : ` (${label})`}`,
    failed: (n: number) => `No se ${n === 1 ? "pudo" : "pudieron"} leer ${plural(n, "archivo")}`,
    files: (n: number) => plural(n, "archivo"),
    analyzed: (n: number) => plural(n, "imagen analizada", "imágenes analizadas"),
    edited: (n: number) => `${plural(n, "imagen", "imágenes")} que editaste`,
    grouped: (n: number) => `${plural(n, "imagen", "imágenes")} en grupos`,
    impact: (files: number, only: number, details: string, elsewhere: number) => {
      const also = elsewhere > 0
        ? ` En la biblioteca se ${elsewhere === 1 ? "conserva" : "conservan"} `
          + `${plural(elsewhere, "imagen", "imágenes")} con copias en otras carpetas.`
        : "";
      return `${plural(files, "archivo indexado", "archivos indexados")}. `
        + `Solo en esta carpeta: ${plural(only, "imagen", "imágenes")}${details}.${also}`;
    },
    removalQuestion: (n: number) =>
      `¿Qué quieres hacer con ${n === 1 ? "la" : "las"} ${plural(n, "imagen", "imágenes")} `
      + "que solo están en esta carpeta?",
    locateDetail: (n: number, path: string) =>
      `Mochi no encontró en esta carpeta ninguno de los archivos que comprobó en ${path} (${plural(n, "archivo")}). `
      + "Si es la carpeta correcta, el próximo escaneo marcará como faltantes los archivos que no encuentre.",
    reattached: (path: string) => `Se volvió a vincular ${path}. Volviendo a escanear.`,
    found: (path: ReactNode) => <>Se encontró en {path}</>,
    progress: (path: string) => `Progreso de indexación de ${path}`,
    pauseLabel: (path: string, paused: boolean) => `${paused ? "Reanudar" : "Pausar"} la indexación de ${path}`,
    reattachLabel: (path: string, candidate: string) => `Volver a vincular ${path} en ${candidate}`,
    quickLabel: (path: string) => `Escaneo rápido de ${path}`,
    rescanLabel: (path: string) => `Volver a escanear ${path}`,
    locateLabel: (path: string) => `Localizar ${path}`,
    removeLabel: (path: string) => `Quitar ${path}`,
    orphanNotice: (n: number) =>
      `Se ${n === 1 ? "conserva" : "conservan"} ${plural(n, "imagen huérfana", "imágenes huérfanas")} `
      + "de carpetas que ya no están disponibles. Se vinculan de nuevo al indexar los mismos archivos.",
    removedOrphans: (n: number) =>
      `Carpeta quitada. Se ${n === 1 ? "conservó" : "conservaron"} `
      + `${plural(n, "imagen huérfana", "imágenes huérfanas")}.`,
    keepDetail: (show: ReactNode) => <>Se conservan las vistas previas, los análisis, las etiquetas, las ediciones
      y la pertenencia a grupos. Para verlos en la biblioteca, activa {show}. Si vuelves a indexar el mismo
      archivo desde cualquier carpeta, se volverá a vincular con todos sus datos.</>,
    deleteDetail: "Elimina definitivamente las vistas previas, los análisis de IA, tus ediciones y tus "
      + "etiquetas, y quita las imágenes de sus grupos. Esta acción es irreversible. Si vuelves a indexar "
      + "la carpeta, empezarás desde cero.",
    emptyIntro: "Mochi indexa archivos RAW y DNG, y exportaciones TIFF, en las carpetas que elijas. "
      + "Lee tus originales sin modificarlos y todo se queda en esta computadora.",
    emptyXmp: "Mochi lee las palabras clave de Lightroom en archivos XMP. Activa “Escribir cambios "
      + "automáticamente en XMP” en Lightroom Classic si tus palabras clave solo están en el catálogo.",
  },
});

/** Why an offline folder cannot be reached, e.g. "Disk not connected (Photos SSD)". */
export function offlineStatus(source: SourceDto): string {
  const t = messages[activeLanguage()];
  switch (source.offlineReason) {
    case "diskNotConnected": return t.disk(source.volumeLabel);
    case "folderMissing": return t.folderMissing;
    default: return t.offline;
  }
}

/** One folder's indexing state, e.g. "120 of 400 files indexed (30%)". */
function sourceStatus(source: SourceDto): string {
  const t = messages[activeLanguage()];
  const { indexing } = source;
  const status = indexingActive(indexing)
    ? [source.indexingPaused ? t.paused : null, formatIndexing(indexing)]
    : !source.scanned ? [source.indexingPaused ? t.pausedBeforeScan : t.scanning]
    : [t.files(source.fileCopies), indexing.failed > 0 ? t.failed(indexing.failed) : null,
      source.indexingPaused ? t.indexingPaused : null];
  return [source.online ? null : offlineStatus(source), ...status].filter(Boolean).join(" · ");
}

/** Asks what happens to a folder's index before removing it. */
function RemoveSourceDialog({ source, onClose, onRemoved }: {
  source: SourceDto;
  onClose: () => void;
  onRemoved: (mode: SourceRemovalMode, orphaned: number) => void;
}) {
  const t = useMessages(messages);
  const [impact, setImpact] = useState<SourceRemovalImpactDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<SourceRemovalMode>("keepOrphans");
  const [pending, setPending] = useState(false);

  useEffect(() => {
    let active = true;
    api.sourceRemovalImpact(source.id).then((loaded) => { if (active) setImpact(loaded); },
      (reason: unknown) => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, [source.id]);

  const remove = async () => {
    setPending(true);
    setError(null);
    try {
      const removed = await api.removeSource(source.id, mode);
      onRemoved(mode, removed.orphanedImages);
    } catch (reason) {
      setError(errorMessage(reason));
      setPending(false);
    }
  };

  const only = impact?.imagesOnlyHere ?? 0;
  const details = impact === null ? [] : [
    impact.analyzedOnlyHere > 0 ? t.analyzed(impact.analyzedOnlyHere) : null,
    impact.editedOnlyHere > 0 ? t.edited(impact.editedOnlyHere) : null,
    impact.inGroupsOnlyHere > 0 ? t.grouped(impact.inGroupsOnlyHere) : null,
  ].filter((part) => part !== null);

  return <Dialog title={t.removeTitle} onClose={() => { if (!pending) onClose(); }}>
    <p className="source-path">{source.displayPath}</p>
    <p className="muted">
      {t.removeIntro}
    </p>
    {impact === null && error === null && <p className="muted">{t.counting}</p>}
    {impact !== null && <div className="removal-impact" aria-live="polite">
      <p>
        {t.impact(impact.fileCopies, only, details.length > 0 ? ` (${details.join(", ")})` : "",
          impact.imagesAlsoElsewhere)}
      </p>
    </div>}
    {impact !== null && only > 0 && <fieldset className="removal-options">
      <legend>{t.removalQuestion(only)}</legend>
      <label className={mode === "keepOrphans" ? "option-card selected" : "option-card"}>
        <span className="option-card-header">
          <input type="radio" name="removal" checked={mode === "keepOrphans"}
            onChange={() => setMode("keepOrphans")} />
          <strong>{t.keepRecords}</strong>
        </span>
        <span className="muted">
          {t.keepDetail(<em>{t.showOrphans}</em>)}
        </span>
      </label>
      <label className={mode === "deleteIndex" ? "option-card selected danger-option" : "option-card danger-option"}>
        <span className="option-card-header">
          <input type="radio" name="removal" checked={mode === "deleteIndex"}
            onChange={() => setMode("deleteIndex")} />
          <strong>{t.deleteIndex}</strong>
        </span>
        <span className="muted">
          {t.deleteDetail}
        </span>
      </label>
    </fieldset>}
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>{t.cancel}</button>
      <button type="button" className={mode === "deleteIndex" && only > 0 ? "danger" : "primary"}
        disabled={pending || impact === null} onClick={() => void remove()}>
        {pending ? t.removing : only === 0 ? t.removeFolder
          : mode === "deleteIndex" ? t.removeDelete : t.removeKeep}
      </button>
    </div>
  </Dialog>;
}

/** Confirms pointing a folder at a location that holds none of its files. */
function ConfirmLocateDialog({ source, outcome, onClose, onConfirmed }: {
  source: SourceDto;
  outcome: Extract<RelocateOutcomeDto, { kind: "needsConfirmation" }>;
  onClose: () => void;
  onConfirmed: () => void;
}) {
  const t = useMessages(messages);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const confirm = async () => {
    setPending(true);
    setError(null);
    try {
      await api.confirmLocateSource(source.id);
      onConfirmed();
    } catch (reason) {
      setError(errorMessage(reason));
      setPending(false);
    }
  };
  return <Dialog title={t.locateTitle} onClose={() => { if (!pending) onClose(); }}>
    <p className="source-path">{outcome.displayPath}</p>
    <p>
      {t.locateDetail(outcome.sampled, source.displayPath)}
    </p>
    <p className="muted">{t.filesUntouched}</p>
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>{t.cancel}</button>
      <button type="button" className="danger" disabled={pending} onClick={() => void confirm()}>
        {pending ? t.reattaching : t.useFolder}
      </button>
    </div>
  </Dialog>;
}

export function SourcesView({ dashboard, onShowOrphans }: {
  dashboard: DashboardDto | null; onShowOrphans: () => void;
}) {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [sources, setSources] = useState<SourceDto[]>([]);
  const [message, setMessage] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<SourceDto | null>(null);
  const [confirming, setConfirming] = useState<{
    source: SourceDto; outcome: Extract<RelocateOutcomeDto, { kind: "needsConfirmation" }>;
  } | null>(null);

  const reload = useCallback(() => {
    void api.sources().then(setSources, (error: unknown) => setMessage(errorMessage(error)));
  }, []);
  // Counts change while indexing runs; the dashboard event drives a refresh.
  useEffect(reload, [reload, dashboard]);

  const add = async () => {
    setAdding(true);
    setMessage(null);
    try {
      const added = await api.addSource();
      if (added !== null && !added.created) setMessage(t.alreadyAdded);
      reload();
    } catch (error) {
      setMessage(errorMessage(error));
    } finally {
      setAdding(false);
    }
  };

  const setPaused = async (source: SourceDto, paused: boolean) => {
    setMessage(null);
    try {
      await api.setSourceIndexingPaused(source.id, paused);
    } catch (error) {
      setMessage(errorMessage(error));
    }
    reload();
  };

  const relocate = async (source: SourceDto, request: Promise<RelocateOutcomeDto>) => {
    setMessage(null);
    try {
      const outcome = await request;
      if (outcome.kind === "relocated") {
        showToast({ message: t.reattached(source.displayPath) });
      } else if (outcome.kind === "needsConfirmation") {
        setConfirming({ source, outcome });
      }
    } catch (error) {
      setMessage(errorMessage(error));
    }
    reload();
  };

  const orphaned = dashboard?.orphanedImages ?? 0;
  return (
    <section className="page">
      <div className="page-header">
        <h1>{t.folders}</h1>
        <button type="button" className="primary" onClick={() => void add()} disabled={adding}>
          {t.add}
        </button>
      </div>
      {message !== null && (
        <p className="notice" role="status">
          {message}
        </p>
      )}
      {sources.length === 0 ? (
        <div className="empty">
          <h2>{t.emptyTitle}</h2>
          <p>
            {t.emptyIntro}
          </p>
          <p className="muted">
            {t.emptyXmp}
          </p>
        </div>
      ) : (
        <ul className="sources">
          {sources.map((source) => {
            const active = indexingActive(source.indexing);
            const { hashed, total } = source.indexing;
            return <li key={source.id} className={source.online ? "source" : "source offline"}>
              <div className="source-info">
                <div className="source-path">{source.displayPath}</div>
                <div className={source.online ? "muted" : "source-offline-status"}>{sourceStatus(source)}</div>
                {!source.online && source.reattachCandidate !== null && <div className="source-candidate">
                  {t.found(<span className="source-path">{source.reattachCandidate}</span>)}
                </div>}
                {active && total > 0 && <progress className="source-progress" max={total} value={hashed}
                  aria-label={t.progress(source.displayPath)} />}
              </div>
              <div className="source-actions">
                {(active || source.indexingPaused) && (
                  <button type="button" onClick={() => void setPaused(source, !source.indexingPaused)}
                    aria-label={t.pauseLabel(source.displayPath, source.indexingPaused)}>
                    {source.indexingPaused ? t.resume : t.pause}
                  </button>
                )}
                {!source.online && source.reattachCandidate !== null && (
                  <button type="button" className="primary"
                    onClick={() => void relocate(source, api.reattachSource(source.id))}
                    aria-label={t.reattachLabel(source.displayPath, source.reattachCandidate)}>
                    {t.reattach}
                  </button>
                )}
                {source.online ? (<>
                  <button type="button" onClick={() => void api.quickRescan(source.id).then(reload)}
                    aria-label={t.quickLabel(source.displayPath)}
                    title={t.quickTitle}>
                    {t.quick}
                  </button>
                  <button type="button" onClick={() => void api.rescan(source.id).then(reload)}
                    aria-label={t.rescanLabel(source.displayPath)}
                    title={t.rescanTitle}>
                    {t.rescan}
                  </button>
                </>) : (
                  <button type="button" onClick={() => void relocate(source, api.locateSource(source.id))}
                    aria-label={t.locateLabel(source.displayPath)}>
                    {t.locate}
                  </button>
                )}
                <button type="button" onClick={() => setRemoving(source)}
                  aria-label={t.removeLabel(source.displayPath)}>
                  {t.remove}
                </button>
              </div>
            </li>;
          })}
        </ul>
      )}
      {orphaned > 0 && (
        <p className="notice orphan-notice">
          {t.orphanNotice(orphaned)}{" "}
          <button type="button" className="link-button" onClick={onShowOrphans}>{t.showLibrary}</button>
        </p>
      )}
      {confirming !== null && <ConfirmLocateDialog source={confirming.source} outcome={confirming.outcome}
        onClose={() => setConfirming(null)}
        onConfirmed={() => {
          showToast({ message: t.reattached(confirming.source.displayPath) });
          setConfirming(null);
          reload();
        }} />}
      {removing !== null && <RemoveSourceDialog source={removing} onClose={() => setRemoving(null)}
        onRemoved={(mode, orphans) => {
          setRemoving(null);
          reload();
          showToast(mode === "keepOrphans" && orphans > 0
            ? { message: t.removedOrphans(orphans),
              action: { label: t.showOrphans, onClick: onShowOrphans } }
            : { message: t.removed });
        }} />}
    </section>
  );
}
