import { useEffect, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    close: "Close dialog",
  },
  es: {
    close: "Cerrar diálogo",
  },
});

const focusable = "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";

export function Dialog({ title, onClose, children }: {
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const titleId = useId();
  const t = useMessages(messages);
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  useEffect(() => { close.current = onClose; }, [onClose]);

  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const first = panel.current?.querySelector<HTMLElement>(focusable);
    (first ?? panel.current)?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close.current();
      } else if (event.key === "Tab") {
        const targets = [...(panel.current?.querySelectorAll<HTMLElement>(focusable) ?? [])];
        if (targets.length === 0) { event.preventDefault(); return; }
        const firstTarget = targets[0];
        const lastTarget = targets.at(-1);
        if (!panel.current?.contains(document.activeElement)) {
          event.preventDefault();
          firstTarget?.focus();
        } else if (event.shiftKey && document.activeElement === firstTarget) {
          event.preventDefault();
          lastTarget?.focus();
        } else if (!event.shiftKey && document.activeElement === lastTarget) {
          event.preventDefault();
          firstTarget?.focus();
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => { document.removeEventListener("keydown", onKeyDown); opener?.focus(); };
  }, []);

  return createPortal(
    <div className="dialog-backdrop" onClick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}>
      <div className="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId}
        ref={panel} tabIndex={-1}>
        <div className="dialog-header">
          <h2 id={titleId}>{title}</h2>
          <button type="button" aria-label={t.close} onClick={onClose}>×</button>
        </div>
        {children}
      </div>
    </div>, document.body,
  );
}
