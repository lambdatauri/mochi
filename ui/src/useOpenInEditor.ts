import { useEffect, useRef, useState } from "react";

import { api, errorMessage, onLightcraftProgress } from "./api";
import type { LightroomPluginStatusDto } from "./bindings/LightroomPluginStatusDto";
import type { ContextMenuItem } from "./components/ContextMenu";
import { useToast } from "./components/Toast";
import { plural } from "./format";
import { openedInLightcraftMessage } from "./views/lightcraft";
import { openedInLightroomMessage } from "./views/LightroomSection";

/** Long enough to stay up for a whole LightCraft handoff. */
const SENDING_TOAST_MS = 10 * 60 * 1000;

/**
 * Right-click items that open chosen images in Lightroom Classic or
 * LightCraft by reference, into the "Opened from Mochi" collection or album.
 * Each editor is offered only when it is there; one handoff runs at a time.
 */
export function useOpenInEditor() {
  const { showToast } = useToast();
  const [lightroom, setLightroom] = useState<LightroomPluginStatusDto | null>(null);
  const [lightcraft, setLightcraft] = useState(false);
  const [sending, setSending] = useState(false);
  const requests = useRef(0);

  useEffect(() => {
    let current = true;
    api.lightroomPlugin().then((plugin) => { if (current) setLightroom(plugin.status); },
      () => { if (current) setLightroom(null); });
    api.lightcraft().then((found) => { if (current) setLightcraft(found.installed); },
      () => { if (current) setLightcraft(false); });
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

  return (ids: string[]): ContextMenuItem[] => {
    const what = ids.length > 1 ? `${plural(ids.length, "image")} ` : "";
    const items: ContextMenuItem[] = [];
    if (lightroom !== null && lightroom !== "unsupported")
      items.push({ label: `Open ${what}in Lightroom Classic`, disabled: sending,
        onSelect: () => void openInLightroom(ids) });
    if (lightcraft)
      items.push({ label: `Open ${what}in LightCraft`, disabled: sending,
        onSelect: () => void openInLightcraft(ids) });
    return items;
  };
}
