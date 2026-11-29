import { useEffect, useRef, useState, type ReactNode } from "react";

import { api, errorMessage, imageUrl } from "../api";
import type { AnalysisStatusDto } from "../bindings/AnalysisStatusDto";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { JobCursorDto } from "../bindings/JobCursorDto";
import type { JobDto } from "../bindings/JobDto";
import type { JobStateDto } from "../bindings/JobStateDto";
import type { QueueDto } from "../bindings/QueueDto";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import {
  formatAgo, formatCount, formatDuration, formatHashing, formatIndexing, formatSince, formatTimestamp,
  indexingActive, plural,
} from "../format";
import { activeLanguage, defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    hashingFolders: "Hashing by folder",
    measuring: " · measuring speed…",
    idle: "Idle",
    paused: "Paused",
    pausedEmpty: "Paused, nothing queued",
    starting: "Starting the AI model…",
    categorizing: "Categorizing",
    waiting: "Waiting to start",
    categorization: "Categorization",
    resumed: "Categorization resumed.",
    resume: "Resume",
    pausing: "Pausing after the current image.",
    pausedToast: "Categorization paused.",
    pause: "Pause",
    stop: "Stop",
    fallback: "The GPU could not be used, so Mochi switched to the CPU, which is much slower.",
    currentImage: "Current image",
    analyze: "Analyze",
    openLibrary: "Open Library",
    remaining: "Remaining",
    done: "Done",
    failed: "Failed",
    stopped: "Stopped",
    rate: "Rate",
    timeLeft: "Time left",
    stopTitle: "Stop categorization?",
    keepGoing: "Keep going",
    stoppedToast: "Categorization stopped. Completed results are kept.",
    jobs: "Jobs",
    jobStates: "Job states",
    loadingJobs: "Loading jobs…",
    job: "Job",
    item: "Item",
    state: "State",
    attempt: "Attempt",
    running: "Running",
    updated: "Updated",
    details: "Details",
    requestedByYou: "Requested by you",
    you: "You",
    more: "More",
    error: "Error",
    lastError: "Last error",
    folder: "Folder",
    requested: "Requested",
    byYou: "By you",
    automatic: "Automatically",
    created: "Created",
    started: "Started",
    jobId: "Job ID",
    loadMore: "Load more jobs",
    loading: "Loading…",
    activity: "Activity",
    library: "Library",
    uniqueImages: "Unique images",
    fileCopies: "File copies",
    previewsReady: "Previews ready",
    previewFailures: "Preview failures",
    offlineImages: "Offline images",
    background: "Background work",
    folderScans: "Folder scans",
    hashing: "Hashing",
    previews: "Previews",
    conversions: "Converting previews to WebP",
    originals: "Mochi never modifies your original files.",
    fileSpeed: (n: number) => ` · ${formatCount(n)} files/s`,
    toDo: (n: number) => `${formatCount(n)} to do`,
    runningCount: (n: number) => `${formatCount(n)} running`,
    failedCount: (n: number) => `${formatCount(n)} failed`,
    runtimeReason: (reason: string) => ` Reason: ${reason}.`,
    runtimeFailed: (reason: string | null) => `The AI model could not run${reason !== null ? `: ${reason}` : "."}`,
    startedAgo: (ago: string) => `Started ${ago}`,
    onBackend: (name: string) => ` · on ${name}`,
    hourly: (n: number) => `${formatCount(n)} / hour`,
    estimate: (duration: string) => `about ${duration}`,
    stopDetail: (queued: number, running: number) =>
      `${plural(queued, "queued image")} will be cancelled.`
      + (running > 0 ? " The image in progress finishes first." : "")
      + " Every completed result is kept, and you can analyze the cancelled images again later.",
    inFolder: (folder: string) => `in ${folder}`,
    attempts: (n: number, max: number) => `${formatCount(n)} of ${formatCount(max)}`,
    elapsed: (since: string) => `for ${since}`,
    duplicates: (n: number) => `${formatCount(n)} duplicates`,
    kinds: {
      source_reconciliation: "Folder scan",
      full_file_hashing: "Hashing",
      metadata_import: "Metadata import",
      preview_generation: "Preview",
      preview_conversion: "Preview conversion",
      ai_analysis: "Categorization",
      ai_plugin: "Analysis plugin",
      vision_embedding: "Scene embedding",
      animal_detection: "Animal names",
      search_projection: "Search index",
      xmp_writeback: "XMP write-back",
      cache_relocation: "Cache move",
      artifact_download: "Download",
    },
    tabs: { running: "Running", queued: "Queued", failed: "Failed", recent: "Finished" },
    states: { running: "Running", queued: "Queued", failed: "Failed", completed: "Done", cancelled: "Cancelled" },
    emptyJobs: {
      running: "No running jobs.", queued: "No queued jobs.", failed: "No failed jobs.", recent: "No finished jobs.",
    },
    emptyAnalysis: (analyze: ReactNode) => <>Nothing to categorize. Select images in Library and choose {analyze}.</>,
  },
  es: {
    hashingFolders: "Huella digital por carpeta",
    measuring: " · midiendo la velocidad…",
    idle: "Sin actividad",
    paused: "En pausa",
    pausedEmpty: "En pausa, sin tareas en cola",
    starting: "Iniciando el modelo de IA…",
    categorizing: "Categorizando",
    waiting: "Esperando para empezar",
    categorization: "Categorización",
    resumed: "Categorización reanudada.",
    resume: "Reanudar",
    pausing: "La categorización se pausará al terminar la imagen actual.",
    pausedToast: "Categorización en pausa.",
    pause: "Pausar",
    stop: "Detener",
    fallback: "Mochi pasó a usar la CPU, que es mucho más lenta, porque no pudo usar la GPU.",
    currentImage: "Imagen actual",
    analyze: "Analizar",
    openLibrary: "Abrir biblioteca",
    remaining: "Pendientes",
    done: "Completadas",
    failed: "Fallidas",
    stopped: "Detenidas",
    rate: "Velocidad",
    timeLeft: "Tiempo restante",
    stopTitle: "¿Detener la categorización?",
    keepGoing: "Continuar",
    stoppedToast: "Categorización detenida. Se conservan los resultados completados.",
    jobs: "Tareas",
    jobStates: "Estados de las tareas",
    loadingJobs: "Cargando tareas…",
    job: "Tarea",
    item: "Elemento",
    state: "Estado",
    attempt: "Intento",
    running: "En curso",
    updated: "Actualización",
    details: "Detalles",
    requestedByYou: "Solicitada por ti",
    you: "Tú",
    more: "Más",
    error: "Error",
    lastError: "Último error",
    folder: "Carpeta",
    requested: "Solicitud",
    byYou: "Por ti",
    automatic: "Automática",
    created: "Creación",
    started: "Inicio",
    jobId: "ID de la tarea",
    loadMore: "Cargar más tareas",
    loading: "Cargando…",
    activity: "Actividad",
    library: "Biblioteca",
    uniqueImages: "Imágenes únicas",
    fileCopies: "Copias de archivos",
    previewsReady: "Vistas previas listas",
    previewFailures: "Vistas previas fallidas",
    offlineImages: "Imágenes sin conexión",
    background: "Trabajo en segundo plano",
    folderScans: "Escaneos de carpetas",
    hashing: "Huella digital",
    previews: "Vistas previas",
    conversions: "Conversión de vistas previas a WebP",
    originals: "Mochi conserva intactos tus archivos originales.",
    fileSpeed: (n: number) => ` · ${formatCount(n)} archivos/s`,
    toDo: (n: number) => `${formatCount(n)} por hacer`,
    runningCount: (n: number) => `${formatCount(n)} en curso`,
    failedCount: (n: number) => `${plural(n, "fallida")}`,
    runtimeReason: (reason: string) => ` Motivo: ${reason}.`,
    runtimeFailed: (reason: string | null) => `No se pudo ejecutar el modelo de IA${reason !== null ? `: ${reason}` : "."}`,
    startedAgo: (ago: string) => `Empezó ${ago}`,
    onBackend: (name: string) => ` · con ${name}`,
    hourly: (n: number) => `${formatCount(n)} / hora`,
    estimate: (duration: string) => `aprox. ${duration}`,
    stopDetail: (queued: number, running: number) =>
      `Se ${queued === 1 ? "cancelará" : "cancelarán"} ${plural(queued, "imagen en cola", "imágenes en cola")}.`
      + (running > 0 ? " Primero terminará el análisis de la imagen en curso." : "")
      + " Se conservan los resultados completados y puedes volver a analizar las imágenes canceladas más tarde.",
    inFolder: (folder: string) => `en ${folder}`,
    attempts: (n: number, max: number) => `${formatCount(n)} de ${formatCount(max)}`,
    elapsed: (since: string) => `desde hace ${since}`,
    duplicates: (n: number) => plural(n, "duplicado"),
    kinds: {
      source_reconciliation: "Escaneo de carpeta",
      full_file_hashing: "Huella digital",
      metadata_import: "Importación de metadatos",
      preview_generation: "Vista previa",
      preview_conversion: "Conversión de vista previa",
      ai_analysis: "Categorización",
      ai_plugin: "Complemento de análisis",
      vision_embedding: "Representación vectorial de escena",
      animal_detection: "Nombres de animales",
      search_projection: "Índice de búsqueda",
      xmp_writeback: "Escritura en XMP",
      cache_relocation: "Traslado de caché",
      artifact_download: "Descarga",
    },
    tabs: { running: "En curso", queued: "En cola", failed: "Fallidas", recent: "Finalizadas" },
    states: {
      running: "En curso", queued: "En cola", failed: "Fallida", completed: "Completada", cancelled: "Cancelada",
    },
    emptyJobs: {
      running: "No hay tareas en curso.", queued: "No hay tareas en cola.",
      failed: "No hay tareas fallidas.", recent: "No hay tareas finalizadas.",
    },
    emptyAnalysis: (analyze: ReactNode) => <>
      No hay imágenes para categorizar. Selecciona imágenes en la biblioteca y elige {analyze}.
    </>,
  },
});

/** Re-read the job list at most this often while work changes. */
const JOB_REREAD_MS = 1500;

const TABS: { id: "running" | "queued" | "failed" | "recent"; states: JobStateDto[] }[] = [
  { id: "running", states: ["running"] },
  { id: "queued", states: ["queued"] },
  { id: "failed", states: ["failed"] },
  { id: "recent", states: ["completed", "cancelled"] },
];

function statesOf(tab: string): JobStateDto[] {
  return TABS.find((item) => item.id === tab)?.states ?? ["running"];
}

function Stat({ label, value, hint }: { label: string; value: number; hint?: string }) {
  return (
    <div className="stat">
      <div className="stat-value">{formatCount(value)}</div>
      <div className="stat-label">{label}</div>
      {hint !== undefined && <div className="stat-hint">{hint}</div>}
    </div>
  );
}

/** Speed and time left while files are being hashed, per folder. */
function HashingSpeed({ dashboard }: { dashboard: DashboardDto }) {
  const t = useMessages(messages);
  const folders = dashboard.hashingFolders.filter((folder) => indexingActive(folder.indexing));
  if (folders.length === 0) return null;
  return <ul className="hashing-folders" aria-label={t.hashingFolders}>
    {folders.map((folder) => {
      const summary = formatHashing(folder.speed, folder.indexing);
      return <li key={folder.sourceId} role="status">
        <strong>{folder.volumeLabel ?? folder.displayPath}</strong>{" "}
        {formatIndexing(folder.indexing)}
        {folder.speed !== null && <>{t.fileSpeed(folder.speed.filesPerSecond)}</>}
        {summary !== null && <> · {summary}</>}
        {folder.speed === null && <span className="muted">{t.measuring}</span>}
      </li>;
    })}
  </ul>;
}

function Queue({ label, queue }: { label: string; queue: QueueDto }) {
  const t = useMessages(messages);
  const pending = queue.queued + queue.running;
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>{pending === 0 ? t.idle : t.toDo(pending)}</td>
      <td>{queue.running > 0 ? t.runningCount(queue.running) : ""}</td>
      <td className={queue.failed > 0 ? "warn" : ""}>
        {queue.failed > 0 ? t.failedCount(queue.failed) : ""}
      </td>
    </tr>
  );
}

function analysisState(analysis: AnalysisStatusDto): { label: string; tone: string } {
  const t = messages[activeLanguage()];
  const pending = analysis.queued + analysis.running;
  if (analysis.paused) return { label: pending > 0 ? t.paused : t.pausedEmpty, tone: "paused" };
  if (analysis.runtime === "starting") return { label: t.starting, tone: "busy" };
  if (analysis.running > 0) return { label: t.categorizing, tone: "busy" };
  if (analysis.queued > 0) return { label: t.waiting, tone: "busy" };
  return { label: t.idle, tone: "idle" };
}

function backendName(backend: AnalysisStatusDto["backend"]): string | null {
  if (backend === "cuda") return "NVIDIA GPU";
  if (backend === "cpu") return "CPU";
  return null;
}

function AnalysisCard({ analysis, onOpenLibrary }: {
  analysis: AnalysisStatusDto; onOpenLibrary: () => void;
}) {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [pending, setPending] = useState(false);
  const [confirmStop, setConfirmStop] = useState(false);
  const state = analysisState(analysis);
  const remaining = analysis.queued + analysis.running;
  const backend = backendName(analysis.backend);

  const run = async (action: () => Promise<unknown>, message: string) => {
    setPending(true);
    try {
      await action();
      showToast({ message });
    } catch (reason) {
      showToast({ message: errorMessage(reason) });
    } finally {
      setPending(false);
    }
  };

  return (
    <section className="analysis-card" aria-labelledby="analysis-title">
      <header className="analysis-header">
        <div>
          <h2 id="analysis-title">{t.categorization}</h2>
          <span className={`status-pill ${state.tone}`}>{state.label}</span>
        </div>
        <div className="analysis-actions">
          {analysis.paused ? (
            <button type="button" className="primary" disabled={pending}
              onClick={() => void run(api.resumeAnalysis, t.resumed)}>{t.resume}</button>
          ) : (
            <button type="button" disabled={pending || remaining === 0}
              onClick={() => void run(api.pauseAnalysis,
                analysis.running > 0 ? t.pausing : t.pausedToast)}>
              {t.pause}
            </button>
          )}
          <button type="button" disabled={pending || remaining === 0} onClick={() => setConfirmStop(true)}>
            {t.stop}
          </button>
        </div>
      </header>

      {analysis.runtime === "fellBack" && (
        <p className="notice warn-notice" role="alert">
          {t.fallback}
          {analysis.runtimeReason !== null && t.runtimeReason(analysis.runtimeReason)}
        </p>
      )}
      {analysis.runtime === "failed" && (
        <p className="notice warn-notice" role="alert">
          {t.runtimeFailed(analysis.runtimeReason)}
        </p>
      )}

      {analysis.currentAssetId !== null ? (
        <div className="analysis-current">
          <img src={imageUrl("thumb", analysis.currentAssetId)} alt="" />
          <div>
            <div className="analysis-file">{analysis.currentFile ?? t.currentImage}</div>
            <div className="muted">
              {analysis.currentStartedAt !== null && t.startedAgo(formatAgo(analysis.currentStartedAt))}
              {backend !== null && t.onBackend(backend)}
            </div>
          </div>
        </div>
      ) : remaining === 0 && (
        <p className="muted">
          {t.emptyAnalysis(<strong>{t.analyze}</strong>)}{" "}
          <button type="button" className="link-button" onClick={onOpenLibrary}>{t.openLibrary}</button>
        </p>
      )}

      <dl className="analysis-numbers">
        <div><dt>{t.remaining}</dt><dd>{formatCount(remaining)}</dd></div>
        <div><dt>{t.done}</dt><dd>{formatCount(analysis.completed)}</dd></div>
        <div><dt>{t.failed}</dt><dd className={analysis.failed > 0 ? "warn" : ""}>{formatCount(analysis.failed)}</dd></div>
        <div><dt>{t.stopped}</dt><dd>{formatCount(analysis.cancelled)}</dd></div>
        <div><dt>{t.rate}</dt><dd>{analysis.imagesPerHour === null ? "—"
          : t.hourly(Math.round(analysis.imagesPerHour))}</dd></div>
        <div><dt>{t.timeLeft}</dt><dd>{analysis.etaSeconds === null ? "—"
          : t.estimate(formatDuration(analysis.etaSeconds))}</dd></div>
      </dl>

      {confirmStop && (
        <Dialog title={t.stopTitle} onClose={() => { if (!pending) setConfirmStop(false); }}>
          <p>
            {t.stopDetail(analysis.queued, analysis.running)}
          </p>
          <div className="dialog-actions">
            <button type="button" onClick={() => setConfirmStop(false)} disabled={pending}>{t.keepGoing}</button>
            <button type="button" className="primary" disabled={pending} onClick={() => {
              setConfirmStop(false);
              void run(api.cancelAnalysis, t.stoppedToast);
            }}>{t.stop}</button>
          </div>
        </Dialog>
      )}
    </section>
  );
}

function JobsTable({ version }: { version: unknown }) {
  const t = useMessages(messages);
  const kinds: Record<string, string> = t.kinds;
  const [tab, setTab] = useState<(typeof TABS)[number]["id"]>("running");
  const [jobs, setJobs] = useState<JobDto[]>([]);
  const [next, setNext] = useState<JobCursorDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const lastRead = useRef(0);
  const shownTab = useRef(tab);
  const generation = useRef(0);
  useEffect(() => {
    const request = ++generation.current;
    // A new tab loads at once; library changes re-read at most every JOB_REREAD_MS.
    const wait = shownTab.current !== tab ? 0
      : Math.max(0, lastRead.current + JOB_REREAD_MS - Date.now());
    shownTab.current = tab;
    const timer = setTimeout(() => {
      lastRead.current = Date.now();
      api.jobs(statesOf(tab)).then((page) => {
        if (request !== generation.current) return;
        setJobs(page.jobs);
        setNext(page.next);
        setError(null);
      }, (reason: unknown) => {
        if (request === generation.current) setError(errorMessage(reason));
      }).finally(() => {
        if (request === generation.current) setLoading(false);
      });
    }, wait);
    return () => clearTimeout(timer);
  }, [tab, version]);

  const loadMore = () => {
    if (next === null) return;
    const request = generation.current;
    void api.jobs(statesOf(tab), next).then((page) => {
      if (request !== generation.current) return;
      setJobs((current) => [...current, ...page.jobs]);
      setNext(page.next);
    }, (reason: unknown) => setError(errorMessage(reason)));
  };

  return (
    <section aria-labelledby="jobs-title">
      <h2 id="jobs-title">{t.jobs}</h2>
      <div className="tabs" role="tablist" aria-label={t.jobStates}>
        {TABS.map((item) => (
          <button key={item.id} type="button" role="tab" id={`jobs-tab-${item.id}`}
            aria-selected={tab === item.id} aria-controls="jobs-panel"
            className={tab === item.id ? "tab active" : "tab"}
            onClick={() => { if (tab !== item.id) { setTab(item.id); setLoading(true); } }}>
            {t.tabs[item.id]}
          </button>
        ))}
      </div>
      <div id="jobs-panel" role="tabpanel" aria-labelledby={`jobs-tab-${tab}`}>
        {error !== null && <p className="notice" role="alert">{error}</p>}
        {loading ? <p className="muted">{t.loadingJobs}</p> : jobs.length === 0 ? (
          <p className="muted">{t.emptyJobs[tab]}</p>
        ) : (
          <table className="jobs">
            <thead>
              <tr><th scope="col">{t.job}</th><th scope="col">{t.item}</th><th scope="col">{t.state}</th>
                <th scope="col">{t.attempt}</th><th scope="col">{tab === "running" ? t.running : t.updated}</th>
                <th scope="col">{t.details}</th></tr>
            </thead>
            <tbody>
              {jobs.map((job) => (
                <tr key={job.id}>
                  <td>{kinds[job.kind] ?? job.kind}{job.origin === "user" &&
                    <span className="badge" title={t.requestedByYou}>{t.you}</span>}</td>
                  <td className="job-target">
                    <div title={job.target ?? undefined}>{job.target ?? "—"}</div>
                    {job.folder !== null && job.folder !== job.target &&
                      <div className="muted small" title={job.folder}>{t.inFolder(job.folder)}</div>}
                  </td>
                  <td><span className={`job-state ${job.state}`}>{t.states[job.state]}</span></td>
                  <td>{job.attempts === 0 ? "—" : t.attempts(job.attempts, job.maxAttempts)}</td>
                  <td>{job.state === "running" ? t.elapsed(formatSince(job.updatedAt)) : formatAgo(job.updatedAt)}</td>
                  <td><details><summary>{job.lastError === null ? t.more
                    : job.state === "failed" ? t.error : t.lastError}</summary>
                    {job.lastError !== null && <p className="job-error">{job.lastError}</p>}
                    <dl className="facts job-facts">
                      <dt>{t.folder}</dt><dd>{job.folder ?? "—"}</dd>
                      <dt>{t.item}</dt><dd>{job.target ?? "—"}</dd>
                      <dt>{t.requested}</dt><dd>{job.origin === "user" ? t.byYou : t.automatic}</dd>
                      <dt>{t.created}</dt><dd>{formatTimestamp(job.createdAt)}</dd>
                      <dt>{job.state === "running" ? t.started : t.updated}</dt><dd>{formatTimestamp(job.updatedAt)}</dd>
                      <dt>{t.jobId}</dt><dd className="hash">{job.id}</dd>
                    </dl>
                  </details></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {next !== null && <button type="button" onClick={loadMore}>{t.loadMore}</button>}
      </div>
    </section>
  );
}

export function ActivityView({ dashboard, onOpenLibrary }: {
  dashboard: DashboardDto | null; onOpenLibrary: () => void;
}) {
  const t = useMessages(messages);
  if (dashboard === null) return <p className="muted">{t.loading}</p>;
  return (
    <section className="page activity-page">
      <h1>{t.activity}</h1>
      <AnalysisCard analysis={dashboard.analysis} onOpenLibrary={onOpenLibrary} />
      <JobsTable version={dashboard} />
      <h2>{t.library}</h2>
      <div className="stats">
        <Stat label={t.uniqueImages} value={dashboard.uniqueImages} />
        <Stat
          label={t.fileCopies}
          value={dashboard.fileCopies}
          hint={t.duplicates(dashboard.duplicateCopies)}
        />
        <Stat label={t.previewsReady} value={dashboard.previewsReady} />
        <Stat label={t.previewFailures} value={dashboard.previewsFailed} />
        <Stat label={t.offlineImages} value={dashboard.offlineImages} />
      </div>
      <h2>{t.background}</h2>
      <table className="queues">
        <tbody>
          <Queue label={t.folderScans} queue={dashboard.scans} />
          <Queue label={t.hashing} queue={dashboard.hashing} />
          <Queue label={t.previews} queue={dashboard.previews} />
          <Queue label={t.conversions} queue={dashboard.conversions} />
        </tbody>
      </table>
      <HashingSpeed dashboard={dashboard} />
      <p className="muted">{t.originals}</p>
    </section>
  );
}
