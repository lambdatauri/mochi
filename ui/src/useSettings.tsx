import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";

import { api } from "./api";
import type { SettingsDto, Theme } from "./types/settings";

const CACHE_KEY = "loupe.theme";
const defaults: SettingsDto = {
  theme: "system", backend: "cpu", activeModelProfile: null, analysisPaused: false,
};

function isTheme(value: unknown): value is Theme {
  return value === "system" || value === "light" || value === "dark";
}

export function cachedTheme(): Theme {
  try {
    const value = localStorage.getItem(CACHE_KEY);
    return isTheme(value) ? value : "system";
  } catch {
    return "system";
  }
}

function applyTheme(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  try { localStorage.setItem(CACHE_KEY, theme); } catch { /* Storage may be disabled. */ }
}

type SettingsContextValue = {
  settings: SettingsDto;
  setTheme: (theme: Theme) => void;
};

const SettingsContext = createContext<SettingsContextValue | null>(null);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [settings, setSettings] = useState<SettingsDto>(() => ({ ...defaults, theme: cachedTheme() }));
  const load = useRef<Promise<SettingsDto> | null>(null);
  const revision = useRef(0);

  useEffect(() => {
    let active = true;
    const startedAt = revision.current;
    load.current = api.getSettings();
    void load.current.then((remote) => {
      if (!active || revision.current !== startedAt) return;
      setSettings(remote);
      applyTheme(remote.theme);
    }, () => { /* Older backends do not expose settings yet. */ });
    return () => { active = false; };
  }, []);

  const setTheme = (theme: Theme) => {
    const changedAt = ++revision.current;
    const next = { ...settings, theme };
    setSettings(next);
    applyTheme(theme);
    void (async () => {
      let current = next;
      try {
        if (load.current !== null) current = { ...await load.current, theme };
      } catch { /* Older backends do not expose settings yet. */ }
      if (revision.current !== changedAt) return;
      try {
        const saved = await api.updateSettings(current);
        if (revision.current === changedAt) {
          setSettings(saved);
          applyTheme(saved.theme);
        }
      } catch { /* Keep theme usable until the settings command is available. */ }
    })();
  };

  return <SettingsContext.Provider value={{ settings, setTheme }}>{children}</SettingsContext.Provider>;
}

export function useSettings(): SettingsContextValue {
  const context = useContext(SettingsContext);
  if (context === null) throw new Error("ThemeProvider is missing");
  return context;
}
