// Interface language. Each module keeps its own English and Spanish strings
// beside the code that shows them; TypeScript checks both have every key.

import { createContext, useContext, type ReactNode } from "react";

import type { LanguageDto } from "./bindings/LanguageDto";

export type Language = "en" | "es";
export type LanguagePreference = LanguageDto;

const CACHE_KEY = "mochi.language";

/** BCP 47 tags for number formatting and the document. */
export const LOCALES: Record<Language, string> = { en: "en-US", es: "es" };

function isPreference(value: unknown): value is LanguagePreference {
  return value === "system" || value === "en" || value === "es";
}

/** The language the operating system prefers, when Mochi has it; English otherwise. */
export function systemLanguage(languages: readonly string[] = navigatorLanguages()): Language {
  for (const tag of languages) {
    const base = tag.toLowerCase().split("-")[0];
    if (base === "es" || base === "en") return base;
  }
  return "en";
}

function navigatorLanguages(): readonly string[] {
  if (typeof navigator === "undefined") return [];
  return navigator.languages.length > 0 ? navigator.languages : [navigator.language];
}

export function resolveLanguage(preference: LanguagePreference): Language {
  return preference === "system" ? systemLanguage() : preference;
}

export function cachedLanguage(): LanguagePreference {
  try {
    const value = localStorage.getItem(CACHE_KEY);
    return isPreference(value) ? value : "system";
  } catch {
    return "system";
  }
}

let active: Language = resolveLanguage(cachedLanguage());

/** The current language, for formatting outside React components. */
export function activeLanguage(): Language {
  return active;
}

/** Switch the interface language and remember the choice for the next launch. */
export function applyLanguage(preference: LanguagePreference): Language {
  active = resolveLanguage(preference);
  document.documentElement.lang = active;
  try { localStorage.setItem(CACHE_KEY, preference); } catch { /* Storage may be disabled. */ }
  return active;
}

export type Messages<T> = Record<Language, T>;

/** English and Spanish strings for one module; Spanish must match English's shape. */
export function defineMessages<T extends object>(messages: { en: T; es: NoInfer<T> }): Messages<T> {
  return messages;
}

const LanguageContext = createContext<Language | null>(null);

export function LanguageProvider({ language, children }: { language: Language; children: ReactNode }) {
  return <LanguageContext.Provider value={language}>{children}</LanguageContext.Provider>;
}

export function useLanguage(): Language {
  return useContext(LanguageContext) ?? active;
}

/** The strings for the current language; re-renders when it changes. */
export function useMessages<T>(messages: Messages<T>): T {
  return messages[useLanguage()];
}
