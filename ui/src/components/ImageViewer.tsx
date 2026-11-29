import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { imageUrl } from "../api";
import { formatCount } from "../format";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    image: "Image",
    close: "Close image",
    previous: "Previous image",
    next: "Next image",
    unavailable: "No preview is available for this image.",
    preview: "Preview",
    position: (current: string, total: string) => `${current} of ${total}`,
  },
  es: {
    image: "Imagen",
    close: "Cerrar imagen",
    previous: "Imagen anterior",
    next: "Imagen siguiente",
    unavailable: "La vista previa de esta imagen no está disponible.",
    preview: "Vista previa",
    position: (current: string, total: string) => `${current} de ${total}`,
  },
});

/** The images around the open one, in the order the current view shows them. */
export interface ViewerNavigation {
  /** Loaded image IDs in view order. */
  ids: string[];
  /** Images in the whole list, when known; more may load past `ids`. */
  total: number | null;
  hasMore: boolean;
  loadMore: () => void;
  /** Show another image; the details panel follows. */
  onOpen: (id: string) => void;
}

/**
 * A full-window preview. Clicking outside the image, Close, or Escape closes
 * it; the arrow buttons and keys move through the view's images, loading the
 * next page at the end of what is loaded.
 */
export function ImageViewer({ assetId, title, navigation, onClose }: {
  assetId: string;
  title: string | null;
  navigation?: ViewerNavigation | undefined;
  onClose: () => void;
}) {
  const closeButton = useRef<HTMLButtonElement>(null);
  const t = useMessages(messages);
  const [failed, setFailed] = useState<string | null>(null);
  // The image Next was pressed on when it had to load more first.
  const [waitingFrom, setWaitingFrom] = useState<string | null>(null);
  const pending = useRef<string | null>(null);

  const ids = navigation?.ids ?? [];
  const index = ids.indexOf(assetId);
  const previous = index > 0 ? ids[index - 1] : undefined;
  const next = index >= 0 && index + 1 < ids.length ? ids[index + 1] : undefined;
  const canLoadMore = index >= 0 && next === undefined && navigation?.hasMore === true;
  const loading = canLoadMore && waitingFrom === assetId;

  const goNext = () => {
    if (next !== undefined) navigation?.onOpen(next);
    else if (canLoadMore && !loading) {
      pending.current = assetId;
      setWaitingFrom(assetId);
      navigation?.loadMore();
    }
  };
  const goPrevious = () => { if (previous !== undefined) navigation?.onOpen(previous); };

  // Continue once the requested page has arrived.
  useEffect(() => {
    if (pending.current !== assetId || next === undefined) return;
    pending.current = null;
    navigation?.onOpen(next);
  }, [assetId, next, navigation]);

  // Keys are handled before the views' own listeners, so Escape closes only
  // the viewer and does not also clear a selection behind it.
  const keys = useRef({ goNext, goPrevious, onClose });
  useEffect(() => { keys.current = { goNext, goPrevious, onClose }; });
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    closeButton.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      const action = { Escape: keys.current.onClose, ArrowRight: keys.current.goNext,
        ArrowLeft: keys.current.goPrevious }[event.key];
      if (action === undefined) {
        // Keep focus inside the viewer.
        if (event.key === "Tab") {
          const buttons = [...document.querySelectorAll<HTMLButtonElement>(".viewer button:not([disabled])")];
          const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
          const to = buttons[(at + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length];
          if (to !== undefined) { event.preventDefault(); to.focus(); }
        }
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      action();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => { window.removeEventListener("keydown", onKeyDown, true); opener?.focus(); };
  }, []);

  // Fetch the neighbours ahead, so moving between images is immediate.
  useEffect(() => {
    for (const id of [previous, next]) {
      if (id !== undefined) new Image().src = imageUrl("preview", id);
    }
  }, [previous, next]);

  const total = navigation?.total ?? (navigation?.hasMore ? null : ids.length);
  const position = index < 0 ? null
    : t.position(formatCount(index + 1), total === null ? `${formatCount(ids.length)}+` : formatCount(total));

  return createPortal(
    <div className="viewer-backdrop" onClick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}>
      <div className="viewer" role="dialog" aria-modal="true" aria-label={title ?? t.image}
        onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
        <button type="button" className="viewer-close" ref={closeButton} aria-label={t.close}
          onClick={onClose}>×</button>
        {navigation !== undefined && <button type="button" className="viewer-nav viewer-previous"
          aria-label={t.previous} disabled={previous === undefined} onClick={goPrevious}>‹</button>}
        {failed === assetId
          ? <p className="viewer-message">{t.unavailable}</p>
          : <img className="viewer-image" key={assetId} src={imageUrl("preview", assetId)}
            alt={title ?? t.preview} onError={() => setFailed(assetId)} />}
        {navigation !== undefined && <button type="button" className="viewer-nav viewer-next"
          aria-label={t.next} disabled={next === undefined && !canLoadMore} onClick={goNext}>
          {loading ? "…" : "›"}
        </button>}
        <p className="viewer-caption">
          {title}{title !== null && position !== null && " · "}{position}
        </p>
      </div>
    </div>, document.body,
  );
}
