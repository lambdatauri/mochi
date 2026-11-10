import { useCallback, useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { LightroomPluginDto } from "../bindings/LightroomPluginDto";
import type { LightroomPluginStatusDto } from "../bindings/LightroomPluginStatusDto";
import type { OpenedInLightroomDto } from "../bindings/OpenedInLightroomDto";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { plural } from "../format";

const STATUS: Record<LightroomPluginStatusDto, string> = {
  unsupported: "Not available",
  notDetected: "Lightroom Classic not found",
  notInstalled: "Not installed",
  outdated: "Update available",
  installed: "Installed",
};

/** The Lightroom Classic plug-in (ADR 0030). Rust decides every state;
 * the section is hidden where Lightroom Classic does not run. */
export function LightroomSection() {
  const { showToast } = useToast();
  const [plugin, setPlugin] = useState<LightroomPluginDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [confirmForget, setConfirmForget] = useState(false);

  const refresh = useCallback(() => {
    api.lightroomPlugin().then((loaded) => { setPlugin(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  useEffect(() => { refresh(); }, [refresh]);

  const act = async (action: () => Promise<LightroomPluginDto | null>, message: string) => {
    setBusy(true);
    try {
      const updated = await action();
      // A canceled folder choice changes nothing.
      if (updated !== null) {
        setPlugin(updated);
        showToast({ message });
      }
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(false);
      setConfirmRemove(false);
      setConfirmForget(false);
    }
  };

  // Nothing shows until Rust says whether Lightroom Classic runs here, or
  // on Linux, under Wine.
  const wine = plugin?.wine ?? null;
  if (plugin === null ? error === null : plugin.status === "unsupported" && wine === null) {
    return null;
  }
  const status = plugin?.status;
  const installed = status === "installed" || status === "outdated";
  const wineReady = wine !== null && wine.prefix !== null;
  // Named after the launcher it runs through, such as "Lightroom Classic
  // (Neutron)"; a plain Wine setup is "(Wine)".
  const launcher = wine?.launcher ?? wine?.found?.launcher ?? null;
  const wineTitle = launcher === null ? "Lightroom Classic under Wine" : `Lightroom Classic (${launcher})`;
  return (
    <section className="settings-section" aria-labelledby="lightroom-title">
      <h2 id="lightroom-title">Lightroom Classic</h2>
      <p className="muted">
        Open a group in Lightroom Classic as a collection. Lightroom adds the original files where
        they are; nothing is copied or moved, and Mochi never opens your Lightroom catalog. This
        needs Mochi&apos;s plug-in in Lightroom Classic.
      </p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {wine !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>{wineTitle}</strong></div>
          {wine.prefix === null ? <>
            <p className="muted small">
              Lightroom Classic has no Linux version. If you run it under Wine, choose the Wine
              folder it runs in.</p>
            {wine.found !== null && <p className="muted small">
              Found &ldquo;{wine.found.shortcut}&rdquo; in {wine.found.prefix}.</p>}
          </> : <>
            <p className="muted small">Wine folder: {wine.prefix}</p>
            <p className="muted small">{wine.shortcut === null
              ? "No Lightroom shortcut was found, so start Lightroom Classic yourself."
              : `Started with \u201c${wine.shortcut}\u201d.`}</p>
          </>}
        </div>
        <div className="card-actions">
          {wine.prefix === null && wine.found !== null && <button type="button" className="primary"
            disabled={busy} onClick={() => void act(api.useFoundLightroomWine,
              `${wineTitle} is set up.`)}>Use it</button>}
          {wine.prefix === null && <button type="button" disabled={busy}
            className={wine.found === null ? "primary" : undefined}
            onClick={() => void act(api.chooseLightroomWinePrefix,
              `${wineTitle} is set up.`)}>Choose Wine folder…</button>}
          {wineReady && <button type="button" disabled={busy}
            onClick={() => setConfirmForget(true)}>Stop using…</button>}
        </div>
      </div></div>}
      {plugin !== null && status !== undefined && status !== "unsupported"
        && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>Mochi plug-in</strong>
            <span className={status === "installed" ? "status-pill ok" : "status-pill"}>{STATUS[status]}</span>
          </div>
          {status === "notDetected" && <p className="muted small">
            Open Lightroom Classic once on this computer, then come back to install the plug-in.</p>}
          {installed && <p className="muted small">
            Restart Lightroom Classic after installing or updating the plug-in. In Lightroom
            Classic, File › Plug-in Extras › Open a Mochi Group… also lists your groups.</p>}
        </div>
        <div className="card-actions">
          {(status === "notInstalled" || status === "notDetected") && <button type="button"
            className="primary" disabled={busy || status === "notDetected"}
            onClick={() => void act(api.installLightroomPlugin,
              "Plug-in installed. Restart Lightroom Classic to use it.")}>Install plug-in</button>}
          {status === "outdated" && <button type="button" className="primary" disabled={busy}
            onClick={() => void act(api.installLightroomPlugin,
              "Plug-in updated. Restart Lightroom Classic to use it.")}>Update plug-in</button>}
          {installed && <button type="button" disabled={busy}
            onClick={() => setConfirmRemove(true)}>Remove…</button>}
        </div>
      </div></div>}
      {confirmRemove && <Dialog title="Remove the Lightroom Classic plug-in" onClose={() => {
        if (!busy) setConfirmRemove(false); }}>
        <p>
          Groups can no longer be opened in Lightroom Classic. Collections and photos already in
          your catalog stay as they are.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirmRemove(false)} disabled={busy}>Cancel</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(
            api.removeLightroomPlugin, "The Lightroom Classic plug-in was removed.")}>Remove</button>
        </div>
      </Dialog>}
      {confirmForget && <Dialog title={`Stop using ${wineTitle}`} onClose={() => {
        if (!busy) setConfirmForget(false); }}>
        <p>
          Mochi removes its plug-in from this Wine folder. Collections and photos already in your
          catalog stay as they are.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirmForget(false)} disabled={busy}>Cancel</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(
            api.forgetLightroomWine, `Mochi no longer uses ${wineTitle}.`)}>
            Stop using</button>
        </div>
      </Dialog>}
    </section>
  );
}

/** What happened when a group was sent, for a toast. */
export function openedInLightroomMessage(opened: OpenedInLightroomDto): string {
  const sent = opened.lightroomStarted
    ? `Sent ${plural(opened.sent, "image")} to Lightroom Classic.`
    : `Sent ${plural(opened.sent, "image")}. Open Lightroom Classic to see the collection.`;
  const left = [
    opened.offline > 0 && `${plural(opened.offline, "image")} in disconnected folders`,
    opened.missing > 0 && `${plural(opened.missing, "image")} no longer on disk`,
    opened.unrepresentable > 0 && `${plural(opened.unrepresentable, "image")} Lightroom cannot open`,
  ].filter((part): part is string => part !== false);
  return left.length === 0 ? sent : `${sent} Left out: ${left.join(", ")}.`;
}
