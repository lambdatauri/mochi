import { useCallback, useEffect, useState } from "react";

import { api, errorMessage, onScenePackProgress } from "../api";
import type { ScenePackDto } from "../bindings/ScenePackDto";
import { DownloadProgress, type DownloadSource, useDownload } from "../components/AiDownload";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatBytes, formatDuration, plural } from "../format";

const SCENE: DownloadSource = {
  title: "Set up scene tags",
  intro: "Mochi will download the scene model and ONNX Runtime, check each against its expected checksum, and test them on this computer. Your photos are never uploaded.",
  allOrNothing: true,
  plan: api.scenePackPlan,
  status: api.scenePackInstallStatus,
  start: api.startScenePackInstall,
  cancel: api.cancelScenePackInstall,
  onProgress: onScenePackProgress,
};

/** How often counts refresh while images are being tagged or updated. */
const REFRESH_MS = 2000;

type Confirm = "run" | "remove" | null;

/** The scene pack (plan §6.7): tags such as milky way or fireworks for every
 * image, computed on this computer. All rules live in Rust. */
export function ScenePackSection() {
  const { showToast } = useToast();
  const [pack, setPack] = useState<ScenePackDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<Confirm>(null);

  const refresh = useCallback(() => {
    api.scenePack().then((loaded) => { setPack(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  const download = useDownload(SCENE, refresh);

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
      <h2 id="scene-title">Scene tags</h2>
      <p className="muted">
        Tags such as milky way, aurora, fireworks, or bird for every image, computed on this
        computer&apos;s processor. New images are tagged as they are added, and Analyze tags the
        images you choose. Turning them off hides them and stops tagging new images.
      </p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {pack !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>Scene pack</strong>
            <span className="status-pill">{statusText(pack)}</span>
            {pack.pending > 0 && <span className="status-pill">{plural(pack.pending, "image")} queued</span>}
          </div>
          <p className="muted small">Tags: {pack.tags.join(", ")}.</p>
          {pack.installed && <p className="muted small">
            {plural(pack.embedded, "image")} tagged
            {pack.missing > 0 && ` · ${plural(pack.missing, "image")} not yet`}
            {pack.diskBytes > 0 && ` · ${formatBytes(pack.diskBytes)} on disk`}.
          </p>}
          {pack.updating > 0 && <p className="muted small" role="status">
            Updating tags on {plural(pack.updating, "image")}…</p>}
          {pack.problem !== null && <p className="form-error small" role="alert">{pack.problem}</p>}
          {!pack.available && <p className="muted small">Not available for this system yet.</p>}
          <DownloadProgress status={download.status} onCancel={api.cancelScenePackInstall} />
        </div>
        <div className="card-actions">
          {pack.available && !pack.installed && <button type="button" className="primary"
            disabled={installing || busy} onClick={() => download.review()}>Download and set up…</button>}
          {pack.installed && <label className="toggle-field">
            <input type="checkbox" checked={pack.enabled} disabled={busy} aria-label="Show scene tags"
              onChange={(event) => { const enabled = event.target.checked;
                void act(async () => {
                  await api.setScenePackEnabled(enabled);
                  // Tags change as each image is rebuilt, which takes a moment.
                  return pack.embedded === 0 ? null
                    : `${enabled ? "Showing" : "Hiding"} scene tags on ${plural(pack.embedded, "image")}…`;
                }); }} />
            On
          </label>}
          {pack.active && pack.missing > 0 && <button type="button" disabled={busy}
            onClick={() => setConfirm("run")}>Run on existing images</button>}
          {pack.installed && <button type="button" disabled={busy || installing}
            onClick={() => setConfirm("remove")}>Remove…</button>}
        </div>
      </div></div>}
      {confirm === "run" && pack !== null && <Dialog title="Tag existing images" onClose={() => setConfirm(null)}>
        <p>
          {plural(pack.missing, "image")} will be tagged in the background, which takes about{" "}
          {formatDuration(pack.estimatedSeconds)} on this computer. You can pause or cancel it with
          analysis in Activity.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>Cancel</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void act(async () =>
            `${plural(await api.runScenePack(), "image")} queued for scene tags.`)}>Tag {plural(pack.missing, "image")}</button>
        </div>
      </Dialog>}
      {confirm === "remove" && pack !== null && <Dialog title="Remove scene tags" onClose={() => setConfirm(null)}>
        <p>
          Removes the scene pack&apos;s files and its tags from {plural(pack.embedded, "image")}.
          Tags you added or removed yourself stay as they are. You can set it up again later.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>Cancel</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(async () => {
            await api.removeScenePack();
            return "The scene pack was removed.";
          })}>Remove</button>
        </div>
      </Dialog>}
      {download.dialog}
    </section>
  );
}

/** The pack's state; whether its tags are shown is the On switch's job. */
function statusText(pack: ScenePackDto): string {
  if (!pack.installed) return "Not set up";
  if (pack.problem !== null) return "Needs attention";
  if (!pack.active) return "Starting…";
  return "Ready";
}
