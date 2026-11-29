// Display formatting only; no library rules live here.

import type { HashingSpeedDto } from "./bindings/HashingSpeedDto";
import type { IndexingProgressDto } from "./bindings/IndexingProgressDto";
import { activeLanguage, defineMessages, LOCALES } from "./i18n";

const messages = defineMessages({
  en: {
    days: (days: number) => `${days} days`,
    justNow: "just now",
    ago: (duration: string) => `${duration} ago`,
    scanning: "Scanning…",
    indexed: (hashed: string, total: string, percent: number) => `${hashed} of ${total} files indexed (${percent}%)`,
    left: (bytes: string) => `${bytes} left`,
    lessThanMinuteLeft: "less than a minute left",
    aboutLeft: (duration: string) => `about ${duration} left`,
  },
  es: {
    days: (days: number) => `${days} días`,
    justNow: "justo ahora",
    ago: (duration: string) => `hace ${duration}`,
    scanning: "Buscando archivos…",
    indexed: (hashed: string, total: string, percent: number) => `${hashed} de ${total} archivos indexados (${percent}%)`,
    left: (bytes: string) => `faltan ${bytes}`,
    lessThanMinuteLeft: "falta menos de un minuto",
    aboutLeft: (duration: string) => `faltan unos ${duration}`,
  },
});

const t = () => messages[activeLanguage()];

const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatBytes(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  const number = value.toLocaleString(LOCALES[activeLanguage()], {
    minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false,
  });
  return `${number} ${UNITS[unit]}`;
}

export function formatCount(value: number): string {
  return value.toLocaleString(LOCALES[activeLanguage()]);
}

const compactCounts = new Map<string, Intl.NumberFormat>();

/** A short count such as "123K" for tight spaces. */
export function formatCompactCount(value: number): string {
  const locale = LOCALES[activeLanguage()];
  let format = compactCounts.get(locale);
  if (format === undefined) {
    format = new Intl.NumberFormat(locale, { notation: "compact" });
    compactCounts.set(locale, format);
  }
  return format.format(value);
}

export function formatShutter(seconds: number | null): string | null {
  if (seconds === null || seconds <= 0) return null;
  if (seconds >= 1) return `${Number(seconds.toFixed(1))} s`;
  return `1/${Math.round(1 / seconds)} s`;
}

export function formatAperture(aperture: number | null): string | null {
  return aperture === null || aperture <= 0 ? null : `f/${Number(aperture.toFixed(1))}`;
}

export function formatFocalLength(millimetres: number | null): string | null {
  return millimetres === null || millimetres <= 0 ? null : `${Math.round(millimetres)} mm`;
}

/** Cameras record local time without a zone, so show it without converting. */
export function formatCaptureTime(seconds: number | null): string | null {
  if (seconds === null) return null;
  const date = new Date(seconds * 1000);
  const pad = (value: number) => String(value).padStart(2, "0");
  return (
    `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())} ` +
    `${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}`
  );
}

/** A count and noun, such as "3 images". Callers pass words in the current language. */
export function plural(count: number, one: string, many = `${one}s`): string {
  return `${formatCount(count)} ${count === 1 ? one : many}`;
}

/** A rough duration such as "3 h 20 min" or "45 s", for estimates. */
export function formatDuration(seconds: number): string {
  if (seconds < 60) return `${Math.max(0, Math.round(seconds))} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return minutes % 60 === 0 ? `${hours} h` : `${hours} h ${minutes % 60} min`;
  return t().days(Math.round(hours / 24));
}

/** Time since an ISO timestamp, such as "5 min ago". */
export function formatAgo(iso: string, now = Date.now()): string {
  const seconds = (now - Date.parse(iso)) / 1000;
  if (!Number.isFinite(seconds)) return "";
  if (seconds < 45) return t().justNow;
  return t().ago(formatDuration(seconds));
}

/** Time elapsed since an ISO timestamp, such as "3 min". */
export function formatSince(iso: string, now = Date.now()): string {
  const seconds = (now - Date.parse(iso)) / 1000;
  return Number.isFinite(seconds) ? formatDuration(seconds) : "";
}

/** A local date and time for an ISO timestamp, such as "2026-09-25 14:05". */
export function formatTimestamp(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** Whether scanning or hashing still has work to do. */
export function indexingActive(progress: IndexingProgressDto): boolean {
  return progress.scanning || progress.hashed + progress.failed < progress.total;
}

/** Whole percent of files hashed; 100 only when every file is. */
export function indexingPercent(progress: IndexingProgressDto): number {
  return progress.total === 0 ? 0 : Math.floor((progress.hashed * 100) / progress.total);
}

/** "120 of 400 files indexed (30%)", or "Scanning…" before any file is found. */
export function formatIndexing(progress: IndexingProgressDto): string {
  if (progress.total === 0) return t().scanning;
  return t().indexed(formatCount(progress.hashed), formatCount(progress.total), indexingPercent(progress));
}

/** "85 MB/s · 28 GB left · about 12 min left"; parts not yet known are left out. */
export function formatHashing(speed: HashingSpeedDto | null, progress: IndexingProgressDto): string | null {
  const parts = [
    speed === null ? null : `${formatBytes(speed.bytesPerSecond)}/s`,
    progress.remainingBytes == null || progress.remainingBytes === 0
      ? null : t().left(formatBytes(progress.remainingBytes)),
    speed?.secondsLeft == null ? null
      : speed.secondsLeft < 60 ? t().lessThanMinuteLeft
      : t().aboutLeft(formatDuration(speed.secondsLeft)),
  ].filter((part) => part !== null);
  return parts.length === 0 ? null : parts.join(" · ");
}
