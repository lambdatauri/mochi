import { useEffect, useRef, useState } from "react";

import { api, errorMessage, onLightcraftProgress } from "./api";
import type { LightroomPluginStatusDto } from "./bindings/LightroomPluginStatusDto";
import type { OpenedInEditorDto } from "./bindings/OpenedInEditorDto";
import type { PixelEditorsDto } from "./bindings/PixelEditorsDto";
import type { ContextMenuItem } from "./components/ContextMenu";
import { useToast } from "./components/Toast";
import { plural } from "./format";
import { openedInLightcraftMessage } from "./views/lightcraft";
import { openedInLightroomMessage } from "./views/LightroomSection";

/** Long enough to stay up for a whole LightCraft handoff. */
const SENDING_TOAST_MS = 10 * 60 * 1000;
/** Images one request may open in a pixel editor (matches Rust). */
export const MAX_EDITOR_IMAGES = 20;

const EDITOR_NAMES = { photoshop: "Photoshop", photocraft: "PhotoCraft" } as const;

/** "Opened 3 images in PhotoCraft. 2 camera RAW files were skipped…" */
export function openedInEditorMessage(editor: keyof typeof EDITOR_NAMES, result: OpenedInEditorDto): string {
  const name = EDITOR_NAMES[editor];
  const parts = [`Opened ${plural(result.opened, "image")} in ${name}.`];
  if (result.skippedRaw > 0)
    parts.push(`${plural(result.skippedRaw, "camera RAW file")} skipped; ${name} cannot open RAW.`);
  const away = result.offline + result.missing + result.unrepresentable;
  if (away > 0) parts.push(`${plural(away, "image")} not available.`);
  return parts.join(" ");
}

/**
 * Right-click items that open chosen images in Lightroom Classic or
 * LightCraft by reference, into the "Opened from Mochi" collection or album,
 * or in Photoshop or PhotoCraft as files (ADR 0039). Each editor is offered
 * only when it is there; one handoff runs at a time.
 */
export function useOpenInEditor() {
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
    const stop = { label: "Stop sending", onClick: () => void api.cancelLightcraftHandoff() };
    const sendingToast = (message: string) =>
      showToast({ message, action: stop, durationMs: SENDING_TOAST_MS });
    sendingToast(`Sending ${plural(ids.length, "image")} to LightCraft…`);
    const unlisten = await onLightcraftProgress((progress) => {
      if (progress.groupId === request && progress.total > 0 && progress.done > 0
        && progress.done < progress.total)
        sendingToast(`Sending to LightCraft… ${progress.done} of ${progress.total}`);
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
    const what = ids.length > 1 ? `${plural(ids.length, "image")} ` : "";
    const items: ContextMenuItem[] = [];
    if (lightroom !== null && lightroom !== "unsupported")
      items.push({ label: `Open ${what}in Lightroom Classic`, disabled: sending,
        onSelect: () => void openInLightroom(ids) });
    if (lightcraft)
      items.push({ label: `Open ${what}in LightCraft`, disabled: sending,
        onSelect: () => void openInLightcraft(ids) });
    for (const editor of ["photoshop", "photocraft"] as const) {
      if (!pixel[editor]) continue;
      const tooMany = ids.length > MAX_EDITOR_IMAGES;
      items.push({
        label: tooMany ? `Open in ${EDITOR_NAMES[editor]} (at most ${MAX_EDITOR_IMAGES} images)`
          : `Open ${what}in ${EDITOR_NAMES[editor]}`,
        disabled: sending || tooMany,
        onSelect: () => void openInPixelEditor(ids, editor),
      });
    }
    return items;
  };
}
