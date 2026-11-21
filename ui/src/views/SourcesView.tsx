import { useCallback, useEffect, useState } from "react";

import { api, errorMessage, type SourceRemovalMode } from "../api";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { RelocateOutcomeDto } from "../bindings/RelocateOutcomeDto";
import type { SourceDto } from "../bindings/SourceDto";
import type { SourceRemovalImpactDto } from "../bindings/SourceRemovalImpactDto";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatIndexing, indexingActive, plural } from "../format";

/** Why an offline folder cannot be reached, e.g. "Disk not connected (Photos SSD)". */
export function offlineStatus(source: SourceDto): string {
  const disk = source.volumeLabel === null ? "" : ` (${source.volumeLabel})`;
  switch (source.offlineReason) {
    case "diskNotConnected": return `Disk not connected${disk}`;
    case "folderMissing": return "Folder not found";
    default: return "Offline";
  }
}

/** One folder's indexing state, e.g. "120 of 400 files indexed (30%)". */
function sourceStatus(source: SourceDto): string {
  const { indexing } = source;
  const prefix = source.online ? "" : `${offlineStatus(source)} · `;
  if (indexingActive(indexing)) {
    return prefix + (source.indexingPaused ? "Paused · " : "") + formatIndexing(indexing);
  }
  if (!source.scanned) return prefix + (source.indexingPaused ? "Paused before scanning" : "Scanning…");
  const failed = indexing.failed > 0 ? ` · ${plural(indexing.failed, "file")} could not be read` : "";
  return prefix + plural(source.fileCopies, "file") + failed +
    (source.indexingPaused ? " · Indexing paused" : "");
}

/** Asks what happens to a folder's index before removing it. */
function RemoveSourceDialog({ source, onClose, onRemoved }: {
  source: SourceDto;
  onClose: () => void;
  onRemoved: (mode: SourceRemovalMode, orphaned: number) => void;
}) {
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
    impact.analyzedOnlyHere > 0 ? plural(impact.analyzedOnlyHere, "analyzed image") : null,
    impact.editedOnlyHere > 0 ? plural(impact.editedOnlyHere, "image") + " you edited" : null,
    impact.inGroupsOnlyHere > 0 ? plural(impact.inGroupsOnlyHere, "image") + " in groups" : null,
  ].filter((part) => part !== null);

  return <Dialog title="Remove folder from Mochi?" onClose={() => { if (!pending) onClose(); }}>
    <p className="source-path">{source.displayPath}</p>
    <p className="muted">
      Only Mochi's index changes. Your photos and XMP sidecars on disk are never touched.
    </p>
    {impact === null && error === null && <p className="muted">Counting what this folder holds…</p>}
    {impact !== null && <div className="removal-impact" aria-live="polite">
      <p>
        {plural(impact.fileCopies, "indexed file")}: {plural(only, "image")} only in this folder
        {details.length > 0 && <> ({details.join(", ")})</>}
        {impact.imagesAlsoElsewhere > 0 && <>, and {plural(impact.imagesAlsoElsewhere, "image")} that
          also {impact.imagesAlsoElsewhere === 1 ? "has" : "have"} copies in other folders and{" "}
          {impact.imagesAlsoElsewhere === 1 ? "stays" : "stay"} in the Library</>}.
      </p>
    </div>}
    {impact !== null && only > 0 && <fieldset className="removal-options">
      <legend>What should happen to the {plural(only, "image")} only in this folder?</legend>
      <label className={mode === "keepOrphans" ? "option-card selected" : "option-card"}>
        <span className="option-card-header">
          <input type="radio" name="removal" checked={mode === "keepOrphans"}
            onChange={() => setMode("keepOrphans")} />
          <strong>Keep the indexed records as orphaned files</strong>
        </span>
        <span className="muted">
          Previews, analyses, tags, edits, and group memberships are kept but hidden from the
          Library unless you turn on <em>Show orphaned files</em>. If the same file is indexed
          again from any folder, it reconnects with everything intact.
        </span>
      </label>
      <label className={mode === "deleteIndex" ? "option-card selected danger-option" : "option-card danger-option"}>
        <span className="option-card-header">
          <input type="radio" name="removal" checked={mode === "deleteIndex"}
            onChange={() => setMode("deleteIndex")} />
          <strong>Delete the folder index</strong>
        </span>
        <span className="muted">
          Permanently deletes their previews, AI analyses, your edits and tags, and removes them
          from groups. This cannot be undone; indexing the folder again starts from scratch.
        </span>
      </label>
    </fieldset>}
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>Cancel</button>
      <button type="button" className={mode === "deleteIndex" && only > 0 ? "danger" : "primary"}
        disabled={pending || impact === null} onClick={() => void remove()}>
        {pending ? "Removing…" : only === 0 ? "Remove folder"
          : mode === "deleteIndex" ? "Remove and delete index" : "Remove and keep records"}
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
  return <Dialog title="Use this folder anyway?" onClose={() => { if (!pending) onClose(); }}>
    <p className="source-path">{outcome.displayPath}</p>
    <p>
      None of the {plural(outcome.sampled, "file")} Mochi checked from {source.displayPath} are in this
      folder. If it is the right folder, files that are not found become missing after the next scan.
    </p>
    <p className="muted">Your photos and XMP sidecars on disk are never touched.</p>
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>Cancel</button>
      <button type="button" className="danger" disabled={pending} onClick={() => void confirm()}>
        {pending ? "Re-attaching…" : "Use this folder"}
      </button>
    </div>
  </Dialog>;
}

export function SourcesView({ dashboard, onShowOrphans }: {
  dashboard: DashboardDto | null; onShowOrphans: () => void;
}) {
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
      if (added !== null && !added.created) setMessage("That folder is already in the library; rescanning it.");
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
        showToast({ message: `${source.displayPath} re-attached. Rescanning it now.` });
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
        <h1>Folders</h1>
        <button type="button" className="primary" onClick={() => void add()} disabled={adding}>
          Add folder…
        </button>
      </div>
      {message !== null && (
        <p className="notice" role="status">
          {message}
        </p>
      )}
      {sources.length === 0 ? (
        <div className="empty">
          <h2>Add your photo folders</h2>
          <p>
            Mochi indexes RAW and DNG files, and TIFF exports, in the folders you choose. It reads your originals but
            never changes them, and everything stays on this computer.
          </p>
          <p className="muted">
            Lightroom keywords are read from XMP sidecars. Enable “Automatically write changes into
            XMP” in Lightroom Classic if your keywords live only in the catalog.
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
                  Found at <span className="source-path">{source.reattachCandidate}</span>
                </div>}
                {active && total > 0 && <progress className="source-progress" max={total} value={hashed}
                  aria-label={`Indexing progress for ${source.displayPath}`} />}
              </div>
              <div className="source-actions">
                {(active || source.indexingPaused) && (
                  <button type="button" onClick={() => void setPaused(source, !source.indexingPaused)}
                    aria-label={`${source.indexingPaused ? "Resume" : "Pause"} indexing ${source.displayPath}`}>
                    {source.indexingPaused ? "Resume" : "Pause"}
                  </button>
                )}
                {!source.online && source.reattachCandidate !== null && (
                  <button type="button" className="primary"
                    onClick={() => void relocate(source, api.reattachSource(source.id))}
                    aria-label={`Re-attach ${source.displayPath} at ${source.reattachCandidate}`}>
                    Re-attach
                  </button>
                )}
                {source.online ? (<>
                  <button type="button" onClick={() => void api.quickRescan(source.id).then(reload)}
                    aria-label={`Quick rescan ${source.displayPath}`}
                    title="Find new, changed, and removed files without reading unchanged ones again">
                    Quick rescan
                  </button>
                  <button type="button" onClick={() => void api.rescan(source.id).then(reload)}
                    aria-label={`Rescan ${source.displayPath}`}
                    title="Rescan, rereading every file whose file ID cannot be confirmed">
                    Rescan
                  </button>
                </>) : (
                  <button type="button" onClick={() => void relocate(source, api.locateSource(source.id))}
                    aria-label={`Locate ${source.displayPath}`}>
                    Locate folder…
                  </button>
                )}
                <button type="button" onClick={() => setRemoving(source)}
                  aria-label={`Remove ${source.displayPath}`}>
                  Remove…
                </button>
              </div>
            </li>;
          })}
        </ul>
      )}
      {orphaned > 0 && (
        <p className="notice orphan-notice">
          {plural(orphaned, "orphaned image")} {orphaned === 1 ? "is" : "are"} kept from folders that
          are no longer available. They reconnect when the same files are indexed again.{" "}
          <button type="button" className="link-button" onClick={onShowOrphans}>Show in Library</button>
        </p>
      )}
      {confirming !== null && <ConfirmLocateDialog source={confirming.source} outcome={confirming.outcome}
        onClose={() => setConfirming(null)}
        onConfirmed={() => {
          showToast({ message: `${confirming.source.displayPath} re-attached. Rescanning it now.` });
          setConfirming(null);
          reload();
        }} />}
      {removing !== null && <RemoveSourceDialog source={removing} onClose={() => setRemoving(null)}
        onRemoved={(mode, orphans) => {
          setRemoving(null);
          reload();
          showToast(mode === "keepOrphans" && orphans > 0
            ? { message: `Folder removed. ${plural(orphans, "image")} kept as orphaned files.`,
              action: { label: "Show orphaned files", onClick: onShowOrphans } }
            : { message: "Folder removed from Mochi." });
        }} />}
    </section>
  );
}
