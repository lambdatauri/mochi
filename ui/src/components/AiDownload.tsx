import { useEffect, useMemo, useRef, useState } from "react";

import type { UnlistenFn } from "@tauri-apps/api/event";

import { api, errorMessage, onAiDownloadProgress } from "../api";
import type { AiDownloadStatusDto } from "../bindings/AiDownloadStatusDto";
import type { DownloadPlanDto } from "../bindings/DownloadPlanDto";
import { formatBytes } from "../format";
import { Dialog } from "./Dialog";
import { useToast } from "./Toast";

const PURPOSES: Record<string, string> = { model: "AI model", cpu: "CPU runtime", cuda: "GPU runtime" };
const STAGES: Record<string, string> = {
  downloading: "Downloading",
  verifying: "Checking",
  installing: "Setting up",
};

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
  // The model the next review is for; `null` means the default setup.
  const profile = useRef<string | null>(null);
  const source = useMemo<DownloadSource>(() => ({
    title: "Download and set up AI",
    intro: "Mochi will download these pinned files, check each against its expected checksum, and set them up. Your photos are never uploaded.",
    allOrNothing: false,
    plan: () => api.downloadPlan(profile.current),
    status: api.downloadStatus,
    start: (artifactIds) => api.startAiDownload(artifactIds, profile.current),
    cancel: api.cancelAiDownload,
    onProgress: onAiDownloadProgress,
  }), []);
  const download = useDownload(source, onFinished);
  return {
    ...download,
    review: (purposes) => { profile.current = null; download.review(purposes); },
    reviewModel: (profileId) => { profile.current = profileId; download.review(); },
  };
}

/** Review, approve, and follow the download of `source`'s pinned files. */
export function useDownload(source: DownloadSource, onFinished: () => void): AiDownload {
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
      setStatus({ running: true, artifactId: null, description: "Starting download", stage: "downloading",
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
        <p>Everything this computer can use is already set up.</p>
        <div className="dialog-actions"><button type="button" onClick={() => setPlan(null)}>Close</button></div>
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
                <span className="muted"> · {PURPOSES[item.purpose] ?? item.purpose} · {formatBytes(item.sizeBytes)} from {item.source}</span></span>
            </label>
          </li>)}
        </ul>
        <dl className="facts">
          <dt>Download</dt><dd>{formatBytes(selectedBytes)}{hosts.length > 0 && ` from ${hosts.join(" and ")}`}</dd>
          <dt>Saved to</dt><dd className="location-path">{plan.destination}</dd>
          <dt>Free space</dt><dd className={plan.enoughSpace ? "" : "warn"}>
            {plan.freeBytes === null ? "Unknown" : formatBytes(plan.freeBytes)}
            {!plan.enoughSpace && ` · about ${formatBytes(plan.requiredBytes)} is needed`}
          </dd>
        </dl>
        {plan.note !== null && <p className="muted small">{plan.note}</p>}
        {error !== null && <p className="form-error" role="alert">{error}</p>}
        <div className="dialog-actions">
          <button type="button" onClick={() => setPlan(null)} disabled={pending}>Cancel</button>
          <button type="button" className="primary" disabled={pending || selected.length === 0 || !plan.enoughSpace}
            onClick={() => void start()}>
            {pending ? "Starting…" : `Download ${formatBytes(selectedBytes)}`}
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
  const [cancelling, setCancelling] = useState(false);
  const overall = status.overallTotal > 0 ? status.overallDone / status.overallTotal : 0;
  return (
    <div className="download-progress" aria-live="polite">
      <div className="download-progress-header">
        <strong>{STAGES[status.stage] ?? "Working"}: {status.description}</strong>
        <button type="button" disabled={cancelling} onClick={() => {
          setCancelling(true);
          void onCancel();
        }}>{cancelling ? "Cancelling…" : "Cancel"}</button>
      </div>
      {status.total > 0 && <progress aria-label="Current file" max={status.total} value={status.done} />}
      <span className="muted small">
        {status.overallTotal > 0 && `${formatBytes(status.overallDone)} of ${formatBytes(status.overallTotal)} · ${Math.floor(overall * 100)}%`}
      </span>
    </div>
  );
}
