import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";

import { api } from "./api";
import type { SystemAccentDto } from "./bindings/SystemAccentDto";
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

/** Expose the OS accent to the theme tokens; a `null` theme keeps the built-in accent. */
export function applySystemAccent(accent: SystemAccentDto, root: HTMLElement = document.documentElement) {
  for (const [theme, value] of [["light", accent.light], ["dark", accent.dark]] as const) {
    if (value === null) {
      root.style.removeProperty(`--sys-accent-${theme}`);
      root.style.removeProperty(`--sys-accent-contrast-${theme}`);
    } else {
      root.style.setProperty(`--sys-accent-${theme}`, value.accent);
      root.style.setProperty(`--sys-accent-contrast-${theme}`, value.contrastText);
    }
  }
}

type SettingsContextValue = {
  settings: SettingsDto;
  setTheme: (theme: Theme) => void;
  /** Save the preferred backend; resolves with the saved settings. */
  setBackend: (backend: SettingsDto["backend"]) => Promise<SettingsDto>;
  /** Re-read settings after another command changed them. */
  reload: () => Promise<void>;
};

const SettingsContext = createContext<SettingsContextValue | null>(null);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [settings, setSettingsState] = useState<SettingsDto>(() => ({ ...defaults, theme: cachedTheme() }));
  // The newest settings, so a save never sends values from an older render.
  const latest = useRef(settings);
  const setSettings = (next: SettingsDto) => {
    latest.current = next;
    setSettingsState(next);
  };
  const load = useRef<Promise<SettingsDto> | null>(null);
  const revision = useRef(0);

  useEffect(() => {
    let active = true;
    api.systemAccent().then(
      (accent) => active && applySystemAccent(accent),
      () => { /* Keep the built-in accent. */ },
    );
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    const startedAt = revision.current;
    load.current = api.getSettings();
    void load.current.then((remote) => {
      if (!active) return;
      if (revision.current !== startedAt) {
        // A change made while loading wins over the stored value it replaces.
        setSettings({ ...remote, theme: latest.current.theme, backend: latest.current.backend });
        return;
      }
      setSettings(remote);
      applyTheme(remote.theme);
    }, () => { /* Older backends do not expose settings yet. */ });
    return () => { active = false; };
  }, []);

  const setTheme = (theme: Theme) => {
    const changedAt = ++revision.current;
    setSettings({ ...latest.current, theme });
    applyTheme(theme);
    void (async () => {
      // Let the initial load land first so its values are not overwritten.
      try {
        if (load.current !== null) await load.current;
      } catch { /* Older backends do not expose settings yet. */ }
      if (revision.current !== changedAt) return;
      const current = { ...latest.current, theme };
      try {
        const saved = await api.updateSettings(current);
        if (revision.current === changedAt) {
          setSettings(saved);
          applyTheme(saved.theme);
        }
      } catch { /* Keep theme usable until the settings command is available. */ }
    })();
  };

  const setBackend = async (backend: SettingsDto["backend"]) => {
    const changedAt = ++revision.current;
    const saved = await api.updateSettings({ ...latest.current, backend });
    if (revision.current === changedAt) setSettings(saved);
    return saved;
  };

  const reload = async () => {
    const changedAt = revision.current;
    const remote = await api.getSettings();
    if (revision.current === changedAt) {
      setSettings(remote);
      applyTheme(remote.theme);
    }
  };

  return <SettingsContext.Provider value={{ settings, setTheme, setBackend, reload }}>
    {children}
  </SettingsContext.Provider>;
}

export function useSettings(): SettingsContextValue {
  const context = useContext(SettingsContext);
  if (context === null) throw new Error("ThemeProvider is missing");
  return context;
}
