import { useEffect, useRef, useState } from "react";

import { api, errorMessage, onLightcraftProgress } from "./api";
import type { LightroomPluginStatusDto } from "./bindings/LightroomPluginStatusDto";
import type { OpenedInEditorDto } from "./bindings/OpenedInEditorDto";
import type { PixelEditorsDto } from "./bindings/PixelEditorsDto";
import type { ContextMenuItem } from "./components/ContextMenu";
import { useToast } from "./components/Toast";
import { formatCount, plural } from "./format";
import { openedInLightcraftMessage } from "./views/lightcraft";
import { openedInLightroomMessage } from "./views/LightroomSection";
import { activeLanguage, defineMessages, useMessages } from "./i18n";

const messages = defineMessages({
  en: {
    stop: "Stop sending",
    opened: (n: number, editor: string) => `Opened ${plural(n, "image")} in ${editor}.`,
    skippedRaw: (n: number, editor: string) => `${plural(n, "camera RAW file")} skipped; ${editor} cannot open RAW.`,
    unavailable: (n: number) => `${plural(n, "image")} not available.`,
    sending: (n: number) => `Sending ${plural(n, "image")} to LightCraft…`,
    progress: (done: number, total: number) => `Sending to LightCraft… ${done} of ${total}`,
    limit: (editor: string, n: number) => `Open in ${editor} (at most ${n} images)`,
    open: (editor: string, n: number) => n > 1
      ? `Open ${plural(n, "image")} in ${editor}` : `Open in ${editor}`,
  },
  es: {
    stop: "Detener el envío",
    opened: (n: number, editor: string) =>
      `${n === 1 ? "Se abrió" : "Se abrieron"} ${plural(n, "imagen", "imágenes")} en ${editor}.`,
    skippedRaw: (n: number, editor: string) =>
      `${editor} no admite RAW. ${n === 1 ? "Se omitió" : "Se omitieron"} `
      + `${plural(n, "archivo RAW de cámara", "archivos RAW de cámara")}.`,
    unavailable: (n: number) => `${plural(n, "imagen no disponible", "imágenes no disponibles")}.`,
    sending: (n: number) => `Enviando ${plural(n, "imagen", "imágenes")} a LightCraft…`,
    progress: (done: number, total: number) =>
      `Enviando a LightCraft… ${formatCount(done)} de ${formatCount(total)}`,
    limit: (editor: string, n: number) => `Abrir en ${editor} (máximo ${formatCount(n)} imágenes)`,
    open: (editor: string, n: number) => n > 1
      ? `Abrir ${plural(n, "imagen", "imágenes")} en ${editor}` : `Abrir en ${editor}`,
  },
});

/** Long enough to stay up for a whole LightCraft handoff. */
const SENDING_TOAST_MS = 10 * 60 * 1000;
/** Images one request may open in a pixel editor (matches Rust). */
export const MAX_EDITOR_IMAGES = 20;

const EDITOR_NAMES = { photoshop: "Photoshop", photocraft: "PhotoCraft" } as const;

/** "Opened 3 images in PhotoCraft. 2 camera RAW files were skipped…" */
export function openedInEditorMessage(editor: keyof typeof EDITOR_NAMES, result: OpenedInEditorDto): string {
  const t = messages[activeLanguage()];
  const name = EDITOR_NAMES[editor];
  const parts = [t.opened(result.opened, name)];
  if (result.skippedRaw > 0)
    parts.push(t.skippedRaw(result.skippedRaw, name));
  const away = result.offline + result.missing + result.unrepresentable;
  if (away > 0) parts.push(t.unavailable(away));
  return parts.join(" ");
}

/**
 * Right-click items that open chosen images in Lightroom Classic or
 * LightCraft by reference, into the "Opened from Mochi" collection or album,
 * or in Photoshop or PhotoCraft as files (ADR 0039). Each editor is offered
 * only when it is there; one handoff runs at a time.
 */
export function useOpenInEditor() {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [lightroom, setLightroom] = useState<LightroomPluginStatusDto | null>(null);
  const [lightcraft, setLightcraft] = useState(false);
  const [pixel, setPixel] = useState<PixelEditorsDto>({ photoshop: false, photocraft: false });
  const [sending, setSending] = useState(false);
  const requests = useRef(0);

  useEffect(() => {
    let current = true;
    api.lightroomPlugin().then((plugin) => { if (current) setLightroom(plugin.status); },
      () => { if (current) setLightroom(null); });
    api.lightcraft().then((found) => { if (current) setLightcraft(found.installed); },
      () => { if (current) setLightcraft(false); });
    api.pixelEditors().then((found) => { if (current) setPixel(found); }, () => undefined);
    return () => { current = false; };
  }, []);

  const openInLightroom = async (ids: string[]) => {
    setSending(true);
    try { showToast({ message: openedInLightroomMessage(await api.openAssetsInLightroom(ids)) }); }
    catch (reason) { showToast({ message: errorMessage(reason) }); }
    finally { setSending(false); }
  };

  const openInLightcraft = async (ids: string[]) => {
    setSending(true);
    const request = `images-${Date.now()}-${++requests.current}`;
    const stop = { label: t.stop, onClick: () => void api.cancelLightcraftHandoff() };
    const sendingToast = (message: string) =>
      showToast({ message, action: stop, durationMs: SENDING_TOAST_MS });
    sendingToast(t.sending(ids.length));
    const unlisten = await onLightcraftProgress((progress) => {
      if (progress.groupId === request && progress.total > 0 && progress.done > 0
        && progress.done < progress.total)
        sendingToast(t.progress(progress.done, progress.total));
    }).catch(() => null);
    try { showToast({ message: openedInLightcraftMessage(await api.openAssetsInLightcraft(ids, request)) }); }
    catch (reason) { showToast({ message: errorMessage(reason) }); }
    finally { unlisten?.(); setSending(false); }
  };

  const openInPixelEditor = async (ids: string[], editor: keyof typeof EDITOR_NAMES) => {
    setSending(true);
    try { showToast({ message: openedInEditorMessage(editor, await api.openAssetsInEditor(ids, editor)) }); }
    catch (reason) { showToast({ message: errorMessage(reason) }); }
    finally { setSending(false); }
  };

  return (ids: string[]): ContextMenuItem[] => {
    const items: ContextMenuItem[] = [];
    if (lightroom !== null && lightroom !== "unsupported")
      items.push({ label: t.open("Lightroom Classic", ids.length), disabled: sending,
        onSelect: () => void openInLightroom(ids) });
    if (lightcraft)
      items.push({ label: t.open("LightCraft", ids.length), disabled: sending,
        onSelect: () => void openInLightcraft(ids) });
    for (const editor of ["photoshop", "photocraft"] as const) {
      if (!pixel[editor]) continue;
      const tooMany = ids.length > MAX_EDITOR_IMAGES;
      items.push({
        label: tooMany ? t.limit(EDITOR_NAMES[editor], MAX_EDITOR_IMAGES)
          : t.open(EDITOR_NAMES[editor], ids.length),
        disabled: sending || tooMany,
        onSelect: () => void openInPixelEditor(ids, editor),
      });
    }
    return items;
  };
}
