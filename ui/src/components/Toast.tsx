import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    dismiss: "Dismiss notification",
  },
  es: {
    dismiss: "Cerrar notificación",
  },
});

export type ToastMessage = {
  message: string;
  action?: { label: string; onClick: () => void };
  durationMs?: number;
};

type ToastContextValue = { showToast: (toast: ToastMessage) => void };
const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const t = useMessages(messages);
  const [toast, setToast] = useState<(ToastMessage & { id: number }) | null>(null);
  useEffect(() => {
    if (toast === null) return;
    const timer = setTimeout(() => setToast(null), toast.durationMs ?? 5000);
    return () => clearTimeout(timer);
  }, [toast]);
  return <ToastContext.Provider value={{ showToast: (message) =>
    setToast({ ...message, id: Date.now() }) }}>
    {children}
    <div className="toast-region" aria-live="polite" aria-atomic="true">
      {toast && <div className="toast" key={toast.id}>
        <span>{toast.message}</span>
        {toast.action && <button type="button" onClick={() => {
          toast.action?.onClick(); setToast(null);
        }}>{toast.action.label}</button>}
        <button type="button" aria-label={t.dismiss} onClick={() => setToast(null)}>×</button>
      </div>}
    </div>
  </ToastContext.Provider>;
}

export function useToast(): ToastContextValue {
  const context = useContext(ToastContext);
  if (context === null) throw new Error("ToastProvider is missing");
  return context;
}
