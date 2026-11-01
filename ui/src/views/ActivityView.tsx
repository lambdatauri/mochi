import { useEffect, useRef, useState } from "react";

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

/** Re-read the job list at most this often while work changes. */
const JOB_REREAD_MS = 1500;

const KIND_LABELS: Record<string, string> = {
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
};

const TABS: { id: string; label: string; states: JobStateDto[] }[] = [
  { id: "running", label: "Running", states: ["running"] },
  { id: "queued", label: "Queued", states: ["queued"] },
  { id: "failed", label: "Failed", states: ["failed"] },
  { id: "recent", label: "Finished", states: ["completed", "cancelled"] },
];

function statesOf(tab: string): JobStateDto[] {
  return TABS.find((item) => item.id === tab)?.states ?? ["running"];
}

const STATE_LABELS: Record<JobStateDto, string> = {
  queued: "Queued",
  running: "Running",
  completed: "Done",
  failed: "Failed",
  cancelled: "Cancelled",
};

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
  const folders = dashboard.hashingFolders.filter((folder) => indexingActive(folder.indexing));
  if (folders.length === 0) return null;
  return <ul className="hashing-folders" aria-label="Hashing by folder">
    {folders.map((folder) => {
      const summary = formatHashing(folder.speed, folder.indexing);
      return <li key={folder.sourceId} role="status">
        <strong>{folder.volumeLabel ?? folder.displayPath}</strong>{" "}
        {formatIndexing(folder.indexing)}
        {folder.speed !== null && <> · {folder.speed.filesPerSecond.toLocaleString()} files/s</>}
        {summary !== null && <> · {summary}</>}
        {folder.speed === null && <span className="muted"> · measuring speed…</span>}
      </li>;
    })}
  </ul>;
}

function Queue({ label, queue }: { label: string; queue: QueueDto }) {
  const pending = queue.queued + queue.running;
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>{pending === 0 ? "Idle" : `${formatCount(pending)} to do`}</td>
      <td>{queue.running > 0 ? `${queue.running} running` : ""}</td>
      <td className={queue.failed > 0 ? "warn" : ""}>
        {queue.failed > 0 ? `${formatCount(queue.failed)} failed` : ""}
      </td>
    </tr>
  );
}

function analysisState(analysis: AnalysisStatusDto): { label: string; tone: string } {
  const pending = analysis.queued + analysis.running;
  if (analysis.paused) return { label: pending > 0 ? "Paused" : "Paused, nothing queued", tone: "paused" };
  if (analysis.runtime === "starting") return { label: "Starting the AI model…", tone: "busy" };
  if (analysis.running > 0) return { label: "Categorizing", tone: "busy" };
  if (analysis.queued > 0) return { label: "Waiting to start", tone: "busy" };
  return { label: "Idle", tone: "idle" };
}

function backendName(backend: AnalysisStatusDto["backend"]): string | null {
  if (backend === "cuda") return "NVIDIA GPU";
  if (backend === "cpu") return "CPU";
  return null;
}

function AnalysisCard({ analysis, onOpenLibrary }: {
  analysis: AnalysisStatusDto; onOpenLibrary: () => void;
}) {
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
          <h2 id="analysis-title">Categorization</h2>
          <span className={`status-pill ${state.tone}`}>{state.label}</span>
        </div>
        <div className="analysis-actions">
          {analysis.paused ? (
            <button type="button" className="primary" disabled={pending}
              onClick={() => void run(api.resumeAnalysis, "Categorization resumed.")}>Resume</button>
          ) : (
            <button type="button" disabled={pending || remaining === 0}
              onClick={() => void run(api.pauseAnalysis,
                analysis.running > 0 ? "Pausing after the current image." : "Categorization paused.")}>
              Pause
            </button>
          )}
          <button type="button" disabled={pending || remaining === 0} onClick={() => setConfirmStop(true)}>
            Stop
          </button>
        </div>
      </header>

      {analysis.runtime === "fellBack" && (
        <p className="notice warn-notice" role="alert">
          The GPU could not be used, so Mochi switched to the CPU, which is much slower.
          {analysis.runtimeReason !== null && <> Reason: {analysis.runtimeReason}.</>}
        </p>
      )}
      {analysis.runtime === "failed" && (
        <p className="notice warn-notice" role="alert">
          The AI model could not run{analysis.runtimeReason !== null ? `: ${analysis.runtimeReason}` : "."}
        </p>
      )}

      {analysis.currentAssetId !== null ? (
        <div className="analysis-current">
          <img src={imageUrl("thumb", analysis.currentAssetId)} alt="" />
          <div>
            <div className="analysis-file">{analysis.currentFile ?? "Current image"}</div>
            <div className="muted">
              {analysis.currentStartedAt !== null && `Started ${formatAgo(analysis.currentStartedAt)}`}
              {backend !== null && ` · on ${backend}`}
            </div>
          </div>
        </div>
      ) : remaining === 0 && (
        <p className="muted">
          Nothing to categorize. Select images in Library and choose <strong>Analyze</strong>.{" "}
          <button type="button" className="link-button" onClick={onOpenLibrary}>Open Library</button>
        </p>
      )}

      <dl className="analysis-numbers">
        <div><dt>Remaining</dt><dd>{formatCount(remaining)}</dd></div>
        <div><dt>Done</dt><dd>{formatCount(analysis.completed)}</dd></div>
        <div><dt>Failed</dt><dd className={analysis.failed > 0 ? "warn" : ""}>{formatCount(analysis.failed)}</dd></div>
        <div><dt>Stopped</dt><dd>{formatCount(analysis.cancelled)}</dd></div>
        <div><dt>Rate</dt><dd>{analysis.imagesPerHour === null ? "—"
          : `${formatCount(Math.round(analysis.imagesPerHour))} / hour`}</dd></div>
        <div><dt>Time left</dt><dd>{analysis.etaSeconds === null ? "—"
          : `about ${formatDuration(analysis.etaSeconds)}`}</dd></div>
      </dl>

      {confirmStop && (
        <Dialog title="Stop categorization?" onClose={() => { if (!pending) setConfirmStop(false); }}>
          <p>
            {plural(analysis.queued, "queued image")} will be cancelled.
            {analysis.running > 0 && " The image in progress finishes first."} Every completed
            result is kept, and you can analyze the cancelled images again later.
          </p>
          <div className="dialog-actions">
            <button type="button" onClick={() => setConfirmStop(false)} disabled={pending}>Keep going</button>
            <button type="button" className="primary" disabled={pending} onClick={() => {
              setConfirmStop(false);
              void run(api.cancelAnalysis, "Categorization stopped. Completed results are kept.");
            }}>Stop</button>
          </div>
        </Dialog>
      )}
    </section>
  );
}

function JobsTable({ version }: { version: unknown }) {
  const [tab, setTab] = useState(TABS[0]?.id ?? "running");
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
      <h2 id="jobs-title">Jobs</h2>
      <div className="tabs" role="tablist" aria-label="Job states">
        {TABS.map((item) => (
          <button key={item.id} type="button" role="tab" id={`jobs-tab-${item.id}`}
            aria-selected={tab === item.id} aria-controls="jobs-panel"
            className={tab === item.id ? "tab active" : "tab"}
            onClick={() => { if (tab !== item.id) { setTab(item.id); setLoading(true); } }}>
            {item.label}
          </button>
        ))}
      </div>
      <div id="jobs-panel" role="tabpanel" aria-labelledby={`jobs-tab-${tab}`}>
        {error !== null && <p className="notice" role="alert">{error}</p>}
        {loading ? <p className="muted">Loading jobs…</p> : jobs.length === 0 ? (
          <p className="muted">No {TABS.find((item) => item.id === tab)?.label.toLowerCase()} jobs.</p>
        ) : (
          <table className="jobs">
            <thead>
              <tr><th scope="col">Job</th><th scope="col">Item</th><th scope="col">State</th>
                <th scope="col">Attempt</th><th scope="col">{tab === "running" ? "Running" : "Updated"}</th>
                <th scope="col">Details</th></tr>
            </thead>
            <tbody>
              {jobs.map((job) => (
                <tr key={job.id}>
                  <td>{KIND_LABELS[job.kind] ?? job.kind}{job.origin === "user" &&
                    <span className="badge" title="Requested by you">You</span>}</td>
                  <td className="job-target">
                    <div title={job.target ?? undefined}>{job.target ?? "—"}</div>
                    {job.folder !== null && job.folder !== job.target &&
                      <div className="muted small" title={job.folder}>in {job.folder}</div>}
                  </td>
                  <td><span className={`job-state ${job.state}`}>{STATE_LABELS[job.state]}</span></td>
                  <td>{job.attempts === 0 ? "—" : `${job.attempts} of ${job.maxAttempts}`}</td>
                  <td>{job.state === "running" ? `for ${formatSince(job.updatedAt)}` : formatAgo(job.updatedAt)}</td>
                  <td><details><summary>{job.lastError === null ? "More"
                    : job.state === "failed" ? "Error" : "Last error"}</summary>
                    {job.lastError !== null && <p className="job-error">{job.lastError}</p>}
                    <dl className="facts job-facts">
                      <dt>Folder</dt><dd>{job.folder ?? "—"}</dd>
                      <dt>Item</dt><dd>{job.target ?? "—"}</dd>
                      <dt>Requested</dt><dd>{job.origin === "user" ? "By you" : "Automatically"}</dd>
                      <dt>Created</dt><dd>{formatTimestamp(job.createdAt)}</dd>
                      <dt>{job.state === "running" ? "Started" : "Updated"}</dt><dd>{formatTimestamp(job.updatedAt)}</dd>
                      <dt>Job ID</dt><dd className="hash">{job.id}</dd>
                    </dl>
                  </details></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {next !== null && <button type="button" onClick={loadMore}>Load more jobs</button>}
      </div>
    </section>
  );
}

export function ActivityView({ dashboard, onOpenLibrary }: {
  dashboard: DashboardDto | null; onOpenLibrary: () => void;
}) {
  if (dashboard === null) return <p className="muted">Loading…</p>;
  return (
    <section className="page activity-page">
      <h1>Activity</h1>
      <AnalysisCard analysis={dashboard.analysis} onOpenLibrary={onOpenLibrary} />
      <JobsTable version={dashboard} />
      <h2>Library</h2>
      <div className="stats">
        <Stat label="Unique images" value={dashboard.uniqueImages} />
        <Stat
          label="File copies"
          value={dashboard.fileCopies}
          hint={`${formatCount(dashboard.duplicateCopies)} duplicates`}
        />
        <Stat label="Previews ready" value={dashboard.previewsReady} />
        <Stat label="Preview failures" value={dashboard.previewsFailed} />
        <Stat label="Offline images" value={dashboard.offlineImages} />
      </div>
      <h2>Background work</h2>
      <table className="queues">
        <tbody>
          <Queue label="Folder scans" queue={dashboard.scans} />
          <Queue label="Hashing" queue={dashboard.hashing} />
          <Queue label="Previews" queue={dashboard.previews} />
          <Queue label="Converting previews to WebP" queue={dashboard.conversions} />
        </tbody>
      </table>
      <HashingSpeed dashboard={dashboard} />
      <p className="muted">Mochi never modifies your original files.</p>
    </section>
  );
}
