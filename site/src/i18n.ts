import { useCallback, useEffect, useState } from "react";
import { content, LANGS, type Content, type Lang } from "./content";

const STORAGE_KEY = "mochi-site-lang";

function isLang(value: string | null | undefined): value is Lang {
  return value != null && (LANGS as string[]).includes(value);
}

function readStored(): Lang | null {
  try {
    const value = window.localStorage.getItem(STORAGE_KEY);
    return isLang(value) ? value : null;
  } catch {
    return null;
  }
}

/**
 * `?lang=es` wins (shareable links), then the visitor's saved choice, then the
 * first of the browser's preferred languages that the site has. English otherwise.
 */
export function detectLang(): Lang {
  const param = new URLSearchParams(window.location.search).get("lang");
  if (isLang(param)) return param;
  const stored = readStored();
  if (stored) return stored;
  for (const tag of navigator.languages ?? [navigator.language]) {
    const base = tag.toLowerCase().split("-")[0];
    if (isLang(base)) return base;
  }
  return "en";
}

export function useLang(): { lang: Lang; t: Content; setLang: (lang: Lang) => void } {
  const [lang, setLangState] = useState<Lang>(detectLang);
  const t = content[lang];

  useEffect(() => {
    document.documentElement.lang = lang;
    document.title = t.meta.title;
    document.querySelector('meta[name="description"]')?.setAttribute("content", t.meta.description);
  }, [lang, t]);

  const setLang = useCallback((next: Lang) => {
    setLangState(next);
    try {
      window.localStorage.setItem(STORAGE_KEY, next);
    } catch {
      // Private mode or blocked storage: the choice lasts for this visit only.
    }
    const url = new URL(window.location.href);
    if (url.searchParams.has("lang")) {
      url.searchParams.set("lang", next);
      window.history.replaceState(null, "", url);
    }
  }, []);

  return { lang, t, setLang };
}
