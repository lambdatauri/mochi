import { useEffect, useMemo, useRef, useState } from "react";

import type { UnlistenFn } from "@tauri-apps/api/event";

import { api, errorMessage, onAiDownloadProgress } from "../api";
import type { AiDownloadStatusDto } from "../bindings/AiDownloadStatusDto";
import type { DownloadPlanDto } from "../bindings/DownloadPlanDto";
import { formatBytes, formatCount } from "../format";
import { defineMessages, useMessages } from "../i18n";
import { Dialog } from "./Dialog";
import { useToast } from "./Toast";

const messages = defineMessages({
  en: {
    title: "Download and set up AI",
    startingDownload: "Starting download",
    ready: "Everything this computer can use is already set up.",
    close: "Close",
    download: "Download",
    destination: "Saved to",
    free: "Free space",
    unknown: "Unknown",
    cancel: "Cancel",
    starting: "Starting…",
    working: "Working",
    cancelling: "Cancelling…",
    currentFile: "Current file",
    itemDetail: (purpose: string, size: string, source: string) => ` · ${purpose} · ${size} from ${source}`,
    downloadSize: (size: string, hosts: string[]) => `${size}${hosts.length > 0 ? ` from ${hosts.join(" and ")}` : ""}`,
    spaceNeeded: (size: string) => ` · about ${size} is needed`,
    downloadButton: (size: string) => `Download ${size}`,
    stage: (label: string, description: string) => `${label}: ${description}`,
    progress: (done: string, total: string, percent: string) => `${done} of ${total} · ${percent}%`,
    intro: "Mochi will download these pinned files, check each against its expected checksum, and set them "
      + "up. Your photos are never uploaded.",
    purposes: { model: "AI model", cpu: "CPU runtime", cuda: "GPU runtime" },
    stages: { downloading: "Downloading", verifying: "Checking", installing: "Setting up" },
  },
  es: {
    title: "Descargar y configurar la IA",
    startingDownload: "Iniciando la descarga",
    ready: "Ya está configurado todo lo que esta computadora puede usar.",
    close: "Cerrar",
    download: "Descarga",
    destination: "Destino",
    free: "Espacio libre",
    unknown: "Desconocido",
    cancel: "Cancelar",
    starting: "Iniciando…",
    working: "En curso",
    cancelling: "Cancelando…",
    currentFile: "Archivo actual",
    itemDetail: (purpose: string, size: string, source: string) => ` · ${purpose} · ${size} desde ${source}`,
    downloadSize: (size: string, hosts: string[]) => `${size}${hosts.length > 0 ? ` desde ${hosts.join(", ")}` : ""}`,
    spaceNeeded: (size: string) => ` · se necesitan unos ${size}`,
    downloadButton: (size: string) => `Descargar ${size}`,
    stage: (label: string, description: string) => `${label}: ${description}`,
    progress: (done: string, total: string, percent: string) => `${done} de ${total} · ${percent}%`,
    intro: "Mochi descargará estas versiones de los archivos, comprobará sus sumas de verificación "
      + "y los configurará. Tus fotos se quedan en esta computadora.",
    purposes: {
      model: "Modelo de IA", cpu: "Entorno de ejecución para CPU", cuda: "Entorno de ejecución para GPU",
    },
    stages: { downloading: "Descargando", verifying: "Verificando", installing: "Configurando" },
  },
});

export type AiDownload = {
  status: AiDownloadStatusDto | null;
  /** Open the approval dialog, preselecting the files for `purposes` (all when omitted). */
  review: (purposes?: string[]) => void;
  dialog: React.ReactNode;
};

export type ModelDownload = AiDownload & {
  /** Open the approval dialog for one model and the runtimes still missing. */
  reviewModel: (profileId: string) => void;
};

/** The commands behind one downloadable set of pinned files. */
export type DownloadSource = {
  title: string;
  intro: string;
  /** Every listed file is required, so the user approves the set as a whole. */
  allOrNothing: boolean;
  plan: () => Promise<DownloadPlanDto>;
  status: () => Promise<AiDownloadStatusDto | null>;
  start: (artifactIds: string[]) => Promise<unknown>;
  cancel: () => Promise<unknown>;
  onProgress: (callback: (status: AiDownloadStatusDto) => void) => Promise<UnlistenFn>;
};

/** Mochi downloads, verifies, and sets up the pinned AI files after approval. */
export function useAiDownload(onFinished: () => void): ModelDownload {
  const t = useMessages(messages);
  // The model the next review is for; `null` means the default setup.
  const profile = useRef<string | null>(null);
  const source = useMemo<DownloadSource>(() => ({
    title: t.title,
    intro: t.intro,
    allOrNothing: false,
    plan: () => api.downloadPlan(profile.current),
    status: api.downloadStatus,
    start: (artifactIds) => api.startAiDownload(artifactIds, profile.current),
    cancel: api.cancelAiDownload,
    onProgress: onAiDownloadProgress,
  }), [t]);
  const download = useDownload(source, onFinished);
  return {
    ...download,
    review: (purposes) => { profile.current = null; download.review(purposes); },
    reviewModel: (profileId) => { profile.current = profileId; download.review(); },
  };
}

/** Review, approve, and follow the download of `source`'s pinned files. */
export function useDownload(source: DownloadSource, onFinished: () => void): AiDownload {
  const t = useMessages(messages);
  const purposes: Record<string, string> = t.purposes;
  const { showToast } = useToast();
  const [status, setStatus] = useState<AiDownloadStatusDto | null>(null);
  const [plan, setPlan] = useState<DownloadPlanDto | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  // Latest callbacks, so the event subscription is made only once.
  const callbacks = useRef({ onFinished, showToast });
  useEffect(() => { callbacks.current = { onFinished, showToast }; });

  useEffect(() => {
    let active = true;
    source.status().then((current) => { if (active) setStatus(current); }, () => undefined);
    const unlisten = source.onProgress((next) => {
      setStatus(next);
      if (!next.running && next.message !== null) {
        callbacks.current.showToast({ message: next.message });
        if (next.stage === "done") callbacks.current.onFinished();
      }
    });
    return () => { active = false; void unlisten.then((stop) => stop()); };
  }, [source]);

  const review = (purposes?: string[]) => {
    setError(null);
    source.plan().then((loaded) => {
      setPlan(loaded);
      setChosen(new Set(loaded.items
        .filter((item) => purposes === undefined || purposes.includes(item.purpose))
        .map((item) => item.artifactId)));
    }, (reason: unknown) => showToast({ message: errorMessage(reason) }));
  };

  const start = async () => {
    if (plan === null) return;
    setPending(true);
    setError(null);
    try {
      await source.start(plan.items.filter((item) => chosen.has(item.artifactId)).map((item) => item.artifactId));
      setStatus({ running: true, artifactId: null, description: t.startingDownload, stage: "downloading",
        done: 0, total: 0, overallDone: 0, overallTotal: 0, message: null, result: null });
      setPlan(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setPending(false);
    }
  };

  const selected = plan?.items.filter((item) => chosen.has(item.artifactId)) ?? [];
  const selectedBytes = selected.reduce((sum, item) => sum + item.sizeBytes, 0);
  const hosts = [...new Set(selected.map((item) => item.source))];

  const dialog = plan && (
    <Dialog title={source.title} onClose={() => { if (!pending) setPlan(null); }}>
      {plan.items.length === 0 ? <>
        <p>{t.ready}</p>
        <div className="dialog-actions"><button type="button" onClick={() => setPlan(null)}>{t.close}</button></div>
      </> : <>
        <p>{source.intro}</p>
        <ul className="download-list">
          {plan.items.map((item) => <li key={item.artifactId}>
            <label>
              <input type="checkbox" checked={chosen.has(item.artifactId)} disabled={source.allOrNothing}
                onChange={() => setChosen((current) => {
                const next = new Set(current);
                if (next.has(item.artifactId)) next.delete(item.artifactId); else next.add(item.artifactId);
                return next;
              })} />
              <span><strong>{item.description}</strong>
                <span className="muted">
                  {t.itemDetail(purposes[item.purpose] ?? item.purpose, formatBytes(item.sizeBytes), item.source)}
                </span>
              </span>
            </label>
          </li>)}
        </ul>
        <dl className="facts">
          <dt>{t.download}</dt><dd>{t.downloadSize(formatBytes(selectedBytes), hosts)}</dd>
          <dt>{t.destination}</dt><dd className="location-path">{plan.destination}</dd>
          <dt>{t.free}</dt><dd className={plan.enoughSpace ? "" : "warn"}>
            {plan.freeBytes === null ? t.unknown : formatBytes(plan.freeBytes)}
            {!plan.enoughSpace && t.spaceNeeded(formatBytes(plan.requiredBytes))}
          </dd>
        </dl>
        {plan.note !== null && <p className="muted small">{plan.note}</p>}
        {error !== null && <p className="form-error" role="alert">{error}</p>}
        <div className="dialog-actions">
          <button type="button" onClick={() => setPlan(null)} disabled={pending}>{t.cancel}</button>
          <button type="button" className="primary" disabled={pending || selected.length === 0 || !plan.enoughSpace}
            onClick={() => void start()}>
            {pending ? t.starting : t.downloadButton(formatBytes(selectedBytes))}
          </button>
        </div>
      </>}
    </Dialog>
  );

  return { status, review, dialog };
}

/** Progress for a running download, with Cancel. */
export function DownloadProgress({ status, onCancel = api.cancelAiDownload }: {
  status: AiDownloadStatusDto | null;
  onCancel?: () => Promise<unknown>;
}) {
  // Mounted only while running, so the Cancel state resets for the next download.
  return status?.running === true ? <RunningDownload status={status} onCancel={onCancel} /> : null;
}

function RunningDownload({ status, onCancel }: {
  status: AiDownloadStatusDto;
  onCancel: () => Promise<unknown>;
}) {
  const t = useMessages(messages);
  const stages: Record<string, string> = t.stages;
  const [cancelling, setCancelling] = useState(false);
  const overall = status.overallTotal > 0 ? status.overallDone / status.overallTotal : 0;
  return (
    <div className="download-progress" aria-live="polite">
      <div className="download-progress-header">
        <strong>{t.stage(stages[status.stage] ?? t.working, status.description)}</strong>
        <button type="button" disabled={cancelling} onClick={() => {
          setCancelling(true);
          void onCancel();
        }}>{cancelling ? t.cancelling : t.cancel}</button>
      </div>
      {status.total > 0 && <progress aria-label={t.currentFile} max={status.total} value={status.done} />}
      <span className="muted small">
        {status.overallTotal > 0 && t.progress(
          formatBytes(status.overallDone), formatBytes(status.overallTotal), formatCount(Math.floor(overall * 100))
        )}
      </span>
    </div>
  );
}
