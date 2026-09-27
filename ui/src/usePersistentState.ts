import { useCallback, useState } from "react";

export const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

function read(key: string): unknown {
  try {
    const raw = localStorage.getItem(key);
    return raw === null ? undefined : JSON.parse(raw);
  } catch {
    return undefined;
  }
}

function write(key: string, value: unknown) {
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* Storage may be disabled. */ }
}

/** A stored number clamped into range, or `fallback` when missing or invalid. */
export function readNumber(key: string, fallback: number, min: number, max: number): number {
  const value = read(key);
  return typeof value === "number" && Number.isFinite(value) ? clamp(value, min, max) : fallback;
}

export function readBoolean(key: string, fallback: boolean): boolean {
  const value = read(key);
  return typeof value === "boolean" ? value : fallback;
}

/**
 * A per-machine layout number. `set` changes it for this session only, such
 * as during a drag; `commit` also stores it.
 */
export function usePersistentNumber(key: string, fallback: number, min: number, max: number) {
  const [value, setValue] = useState(() => readNumber(key, fallback, min, max));
  const set = useCallback((next: number) => setValue(clamp(next, min, max)), [min, max]);
  const commit = useCallback((next: number) => {
    const clamped = clamp(next, min, max);
    setValue(clamped);
    write(key, clamped);
  }, [key, min, max]);
  return [value, set, commit] as const;
}

export function usePersistentBoolean(key: string, fallback: boolean) {
  const [value, setValue] = useState(() => readBoolean(key, fallback));
  const commit = useCallback((next: boolean) => { setValue(next); write(key, next); }, [key]);
  return [value, commit] as const;
}
