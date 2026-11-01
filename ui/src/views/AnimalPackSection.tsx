import { useCallback, useEffect, useState } from "react";

import { api, errorMessage, onAnimalPackProgress } from "../api";
import type { AnimalPackDto } from "../bindings/AnimalPackDto";
import { DownloadProgress, type DownloadSource, useDownload } from "../components/AiDownload";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatBytes, formatDuration, plural } from "../format";

const ANIMALS: DownloadSource = {
  title: "Set up animal names",
  intro: "Mochi will download the animal detector, the species model, and the species list, check each against its expected checksum, and test them on this computer. Your photos are never uploaded.",
  allOrNothing: true,
  plan: api.animalPackPlan,
  status: api.animalPackInstallStatus,
  start: api.startAnimalPackInstall,
  cancel: api.cancelAnimalPackInstall,
  onProgress: onAnimalPackProgress,
};

/** How often counts refresh while images are being looked at or updated. */
const REFRESH_MS = 2000;

type Confirm = "run" | "remove" | null;

/** The animal pack (plan §6.7): finds animals in images scene tags mark as
 * likely and names their species. All rules live in Rust. */
export function AnimalPackSection() {
  const { showToast } = useToast();
  const [pack, setPack] = useState<AnimalPackDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<Confirm>(null);

  const refresh = useCallback(() => {
    api.animalPack().then((loaded) => { setPack(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  const download = useDownload(ANIMALS, refresh);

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
      <h2 id="animals-title">Animal names</h2>
      <p className="muted">
        Finds animals in the images scene tags mark as likely and names them, such as
        &ldquo;canada goose&rdquo; or, when unsure, &ldquo;deer&rdquo; or &ldquo;bird&rdquo;.
        Computed on this computer&apos;s processor; new images are named as they are tagged.
      </p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {pack !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>Animal pack</strong>
            <span className="status-pill">{statusText(pack)}</span>
            {pack.pending > 0 && <span className="status-pill">{plural(pack.pending, "image")} queued</span>}
          </div>
          {!pack.sceneReady && <p className="muted small">Set up scene tags first; the animal pack builds on them.</p>}
          {!pack.installed && pack.sceneReady && <p className="muted small">
            Downloads {formatBytes(pack.downloadBytes)}.</p>}
          {pack.installed && <p className="muted small">
            {plural(pack.withAnimals, "image")} with animals
            {` of ${plural(pack.detected, "image")} checked`}
            {pack.missing > 0 && ` · ${plural(pack.missing, "image")} not yet`}
            {pack.diskBytes > 0 && ` · ${formatBytes(pack.diskBytes)} on disk`}.
          </p>}
          {pack.updating > 0 && <p className="muted small" role="status">
            Updating tags on {plural(pack.updating, "image")}…</p>}
          {pack.problem !== null && <p className="form-error small" role="alert">{pack.problem}</p>}
          <DownloadProgress status={download.status} onCancel={api.cancelAnimalPackInstall} />
        </div>
        <div className="card-actions">
          {pack.sceneReady && !pack.installed && <button type="button" className="primary"
            disabled={installing || busy} onClick={() => download.review()}>Download and set up…</button>}
          {pack.installed && <label className="toggle-field">
            <input type="checkbox" checked={pack.enabled} disabled={busy} aria-label="Show animal names"
              onChange={(event) => { const enabled = event.target.checked;
                void act(async () => {
                  await api.setAnimalPackEnabled(enabled);
                  return pack.detected === 0 ? null
                    : `${enabled ? "Showing" : "Hiding"} animal names on ${plural(pack.withAnimals, "image")}…`;
                }); }} />
            On
          </label>}
          {pack.active && (pack.missing > 0 || pack.unknown > 0) && <button type="button" disabled={busy}
            onClick={() => setConfirm("run")}>Run on existing images</button>}
          {pack.installed && <button type="button" disabled={busy || installing}
            onClick={() => setConfirm("remove")}>Remove…</button>}
        </div>
      </div></div>}
      {confirm === "run" && pack !== null && <Dialog title="Name animals in existing images" onClose={() => setConfirm(null)}>
        <p>
          {pack.unknown > 0
            ? `Mochi will pick the likely animal images among ${plural(pack.missing + pack.unknown, "scene-tagged image")} and look at them in the background.`
            : `${plural(pack.missing, "likely animal image")} will be looked at in the background, which takes about ${formatDuration(pack.estimatedSeconds)} on this computer.`}
          {" "}You can pause or cancel it with analysis in Activity.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>Cancel</button>
          <button type="button" className="primary" disabled={busy} onClick={() => void act(async () =>
            `${plural(await api.runAnimalPack(), "image")} queued for animal names.`)}>Start</button>
        </div>
      </Dialog>}
      {confirm === "remove" && pack !== null && <Dialog title="Remove animal names" onClose={() => setConfirm(null)}>
        <p>
          Removes the animal pack&apos;s files and its names from {plural(pack.withAnimals, "image")}.
          Tags you added or removed yourself stay as they are. You can set it up again later.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirm(null)} disabled={busy}>Cancel</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(async () => {
            await api.removeAnimalPack();
            return "The animal pack was removed.";
          })}>Remove</button>
        </div>
      </Dialog>}
      {download.dialog}
    </section>
  );
}

/** The pack's state; whether its names are shown is the On switch's job. */
function statusText(pack: AnimalPackDto): string {
  if (!pack.installed) return "Not set up";
  if (pack.problem !== null) return "Needs attention";
  if (!pack.active) return "Starting…";
  return "Ready";
}
