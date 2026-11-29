import { useCallback, useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { LightroomPluginDto } from "../bindings/LightroomPluginDto";
import type { LightroomPluginStatusDto } from "../bindings/LightroomPluginStatusDto";
import type { OpenedInLightroomDto } from "../bindings/OpenedInLightroomDto";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { plural } from "../format";
import { activeLanguage, defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    title: "Lightroom Classic",
    wineTitle: "Lightroom Classic under Wine",
    noShortcut: "No Lightroom shortcut was found, so start Lightroom Classic yourself.",
    useFound: "Use it",
    chooseWine: "Choose Wine folder…",
    forget: "Stop using…",
    plugin: "Mochi plug-in",
    installHint: "Open Lightroom Classic once on this computer, then come back to install the plug-in.",
    installed: "Plug-in installed. Restart Lightroom Classic to use it.",
    updated: "Plug-in updated. Restart Lightroom Classic to use it.",
    install: "Install plug-in",
    update: "Update plug-in",
    removePrompt: "Remove…",
    removeTitle: "Remove the Lightroom Classic plug-in",
    cancel: "Cancel",
    removed: "The Lightroom Classic plug-in was removed.",
    remove: "Remove",
    stopUsing: "Stop using",
    status: {
      unsupported: "Not available",
      notDetected: "Lightroom Classic not found",
      notInstalled: "Not installed",
      outdated: "Update available",
      installed: "Installed",
    } satisfies Record<LightroomPluginStatusDto, string>,
    intro: "Open a group in Lightroom Classic as a collection. Lightroom adds the original files where " +
      "they are; nothing is copied or moved, and Mochi never opens your Lightroom catalog. This " +
      "needs Mochi's plug-in in Lightroom Classic.",
    wineHint: "Lightroom Classic has no Linux version. If you run it under Wine, choose the Wine " +
      "folder it runs in.",
    restartHint: "Restart Lightroom Classic after installing or updating the plug-in. In Lightroom " +
      "Classic, File › Plug-in Extras › Open a Mochi Group… also lists your groups.",
    removeHint: "Groups can no longer be opened in Lightroom Classic. Collections and photos already in " +
      "your catalog stay as they are.",
    forgetHint: "Mochi removes its plug-in from this Wine folder. Collections and photos already in your " +
      "catalog stay as they are.",
    launcherTitle: (launcher: string) => `Lightroom Classic (${launcher})`,
    foundShortcut: (shortcut: string, prefix: string) => `Found “${shortcut}” in ${prefix}.`,
    wineFolder: (prefix: string) => `Wine folder: ${prefix}`,
    startedWith: (shortcut: string) => `Started with “${shortcut}”.`,
    setUp: (title: string) => `${title} is set up.`,
    forgetTitle: (title: string) => `Stop using ${title}`,
    forgotten: (title: string) => `Mochi no longer uses ${title}.`,
    sent: (n: number) => `Sent ${plural(n, "image")} to Lightroom Classic.`,
    sentWithoutLaunch: (n: number) =>
      `Sent ${plural(n, "image")}. Open Lightroom Classic to see the collection.`,
    offline: (n: number) => `${plural(n, "image")} in disconnected folders`,
    missing: (n: number) => `${plural(n, "image")} no longer on disk`,
    unrepresentable: (n: number) => `${plural(n, "image")} Lightroom cannot open`,
    leftOut: (sent: string, left: string) => `${sent} Left out: ${left}.`,
  },
  es: {
    title: "Lightroom Classic",
    wineTitle: "Lightroom Classic con Wine",
    noShortcut: "No se encontró un acceso directo a Lightroom. Inicia Lightroom Classic manualmente.",
    useFound: "Usar esta carpeta",
    chooseWine: "Elegir carpeta de Wine…",
    forget: "Dejar de usar…",
    plugin: "Complemento de Mochi",
    installHint: "Abre Lightroom Classic una vez en este equipo y luego vuelve para instalar el complemento.",
    installed: "Complemento instalado. Reinicia Lightroom Classic para usarlo.",
    updated: "Complemento actualizado. Reinicia Lightroom Classic para usarlo.",
    install: "Instalar complemento",
    update: "Actualizar complemento",
    removePrompt: "Quitar…",
    removeTitle: "Quitar el complemento de Lightroom Classic",
    cancel: "Cancelar",
    removed: "Se quitó el complemento de Lightroom Classic.",
    remove: "Quitar",
    stopUsing: "Dejar de usar",
    status: {
      unsupported: "No disponible",
      notDetected: "No se encontró Lightroom Classic",
      notInstalled: "Sin instalar",
      outdated: "Actualización disponible",
      installed: "Instalado",
    },
    intro: "Abre un grupo en Lightroom Classic como una colección. Lightroom agrega los archivos " +
      "originales desde su ubicación, sin copiarlos ni moverlos. Mochi nunca abre tu catálogo de Lightroom. " +
      "Para usar esta función, instala el complemento de Mochi en Lightroom Classic.",
    wineHint: "Lightroom Classic no tiene una versión para Linux. Si lo usas con Wine, elige la carpeta " +
      "de Wine donde está instalado.",
    // The plug-in registers this menu command in English.
    restartHint: "Reinicia Lightroom Classic después de instalar o actualizar el complemento. En Lightroom " +
      "Classic también puedes ver tus grupos en Archivo › Extras de plugin › Open a Mochi Group…",
    removeHint: "Ya no podrás abrir grupos en Lightroom Classic. Las colecciones y fotos que ya están " +
      "en tu catálogo se conservan.",
    forgetHint: "Mochi quitará su complemento de esta carpeta de Wine. Las colecciones y fotos que ya están " +
      "en tu catálogo se conservan.",
    launcherTitle: (launcher: string) => `Lightroom Classic (${launcher})`,
    foundShortcut: (shortcut: string, prefix: string) => `Se encontró «${shortcut}» en ${prefix}.`,
    wineFolder: (prefix: string) => `Carpeta de Wine: ${prefix}`,
    startedWith: (shortcut: string) => `Se inicia con «${shortcut}».`,
    setUp: (title: string) => `Se configuró ${title}.`,
    forgetTitle: (title: string) => `Dejar de usar ${title}`,
    forgotten: (title: string) => `Mochi ya no usa ${title}.`,
    sent: (n: number) =>
      `Se ${n === 1 ? "envió" : "enviaron"} ${plural(n, "imagen", "imágenes")} a Lightroom Classic.`,
    sentWithoutLaunch: (n: number) =>
      `Se ${n === 1 ? "envió" : "enviaron"} ${plural(n, "imagen", "imágenes")}. ` +
      "Abre Lightroom Classic para ver la colección.",
    offline: (n: number) => `${plural(n, "imagen", "imágenes")} en carpetas desconectadas`,
    missing: (n: number) =>
      plural(n, "imagen que ya no está en el disco", "imágenes que ya no están en el disco"),
    unrepresentable: (n: number) => `${plural(n, "imagen", "imágenes")} que Lightroom no puede abrir`,
    leftOut: (sent: string, left: string) => `${sent} Imágenes omitidas: ${left}.`,
  },
});

/** The Lightroom Classic plug-in (ADR 0030). Rust decides every state;
 * the section is hidden where Lightroom Classic does not run. */
export function LightroomSection() {
  const t = useMessages(messages);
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
  const wineTitle = launcher === null ? t.wineTitle : t.launcherTitle(launcher);
  return (
    <section className="settings-section" aria-labelledby="lightroom-title">
      <h2 id="lightroom-title">{t.title}</h2>
      <p className="muted">
        {t.intro}
      </p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {wine !== null && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>{wineTitle}</strong></div>
          {wine.prefix === null ? <>
            <p className="muted small">
              {t.wineHint}</p>
            {wine.found !== null && <p className="muted small">
              {t.foundShortcut(wine.found.shortcut, wine.found.prefix)}</p>}
          </> : <>
            <p className="muted small">{t.wineFolder(wine.prefix)}</p>
            <p className="muted small">{wine.shortcut === null
              ? t.noShortcut
              : t.startedWith(wine.shortcut)}</p>
          </>}
        </div>
        <div className="card-actions">
          {wine.prefix === null && wine.found !== null && <button type="button" className="primary"
            disabled={busy} onClick={() => void act(api.useFoundLightroomWine,
              t.setUp(wineTitle))}>{t.useFound}</button>}
          {wine.prefix === null && <button type="button" disabled={busy}
            className={wine.found === null ? "primary" : undefined}
            onClick={() => void act(api.chooseLightroomWinePrefix,
              t.setUp(wineTitle))}>{t.chooseWine}</button>}
          {wineReady && <button type="button" disabled={busy}
            onClick={() => setConfirmForget(true)}>{t.forget}</button>}
        </div>
      </div></div>}
      {plugin !== null && status !== undefined && status !== "unsupported"
        && <div className="folder-rows"><div className="folder-row">
        <div className="folder-row-text">
          <div className="option-card-header"><strong>{t.plugin}</strong>
            <span className={status === "installed" ? "status-pill ok" : "status-pill"}>{t.status[status]}</span>
          </div>
          {status === "notDetected" && <p className="muted small">
            Open Lightroom Classic once on this computer, then come back to install the plug-in.</p>}
          {installed && <p className="muted small">
            {t.restartHint}</p>}
        </div>
        <div className="card-actions">
          {(status === "notInstalled" || status === "notDetected") && <button type="button"
            className="primary" disabled={busy || status === "notDetected"}
            onClick={() => void act(api.installLightroomPlugin,
              t.installed)}>{t.install}</button>}
          {status === "outdated" && <button type="button" className="primary" disabled={busy}
            onClick={() => void act(api.installLightroomPlugin,
              t.updated)}>{t.update}</button>}
          {installed && <button type="button" disabled={busy}
            onClick={() => setConfirmRemove(true)}>{t.removePrompt}</button>}
        </div>
      </div></div>}
      {confirmRemove && <Dialog title={t.removeTitle} onClose={() => {
        if (!busy) setConfirmRemove(false); }}>
        <p>
          {t.removeHint}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirmRemove(false)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(
            api.removeLightroomPlugin, t.removed)}>{t.remove}</button>
        </div>
      </Dialog>}
      {confirmForget && <Dialog title={t.forgetTitle(wineTitle)} onClose={() => {
        if (!busy) setConfirmForget(false); }}>
        <p>
          {t.forgetHint}
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setConfirmForget(false)} disabled={busy}>{t.cancel}</button>
          <button type="button" className="danger" disabled={busy} onClick={() => void act(
            api.forgetLightroomWine, t.forgotten(wineTitle))}>
            {t.stopUsing}</button>
        </div>
      </Dialog>}
    </section>
  );
}

/** What happened when a group was sent, for a toast. */
export function openedInLightroomMessage(opened: OpenedInLightroomDto): string {
  const t = messages[activeLanguage()];
  const sent = opened.lightroomStarted
    ? t.sent(opened.sent)
    : t.sentWithoutLaunch(opened.sent);
  const left = [
    opened.offline > 0 && t.offline(opened.offline),
    opened.missing > 0 && t.missing(opened.missing),
    opened.unrepresentable > 0 && t.unrepresentable(opened.unrepresentable),
  ].filter((part): part is string => part !== false);
  return left.length === 0 ? sent : t.leftOut(sent, left.join(", "));
}
