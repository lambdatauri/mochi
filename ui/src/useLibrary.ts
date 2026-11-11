import { useCallback, useEffect, useRef, useState } from "react";

import { api, errorMessage } from "./api";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";

const REFRESH_INTERVAL_MS = 1500;

type Library = {
  assets: AssetTileDto[];
  /** Every matching image, known once the first page arrives. */
  total: number | null;
  hasMore: boolean;
  loadMore: () => void;
  /** Report the first and last tile index on screen, so refreshes can follow the viewport. */
  onVisibleRange: (first: number, last: number) => void;
  loading: boolean;
  error: string | null;
};

/** One fetched page: `assets[offset .. offset + length)`, read after `after`. */
type Page = {
  after: CursorDto | null;
  offset: number;
  length: number;
  /** The library version this page was last read at. */
  stamp: number;
};

type Store = {
  assets: AssetTileDto[];
  pages: Page[];
  next: CursorDto | null;
  total: number | null;
};

type View = Pick<Library, "assets" | "total" | "hasMore">;

const emptyStore = (): Store => ({ assets: [], pages: [], next: null, total: null });

const sameTile = (a: AssetTileDto, b: AssetTileDto) =>
  a.id === b.id && a.name === b.name && a.displayPath === b.displayPath
  && a.fileCopies === b.fileCopies && a.online === b.online && a.preview === b.preview
  && a.orphaned === b.orphaned;

/**
 * Keyset-paged library tiles. `version` changes when the library changes.
 * Only the first page (for the total) and the pages on screen are then read
 * again, so the cost of a refresh does not grow with how far the user has
 * scrolled. Pages off screen are refreshed once they scroll into view.
 *
 * A refreshed page whose images are unchanged is patched in place. When
 * images were added or removed inside it, the pages after it are dropped and
 * load again on demand, since their keyset cursors no longer line up.
 */
export function useLibrary(version: unknown, filter: LibraryFilterDto): Library {
  const [view, setView] = useState<View>({ assets: [], total: null, hasMore: true });
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const store = useRef<Store>(emptyStore());
  const currentFilter = useRef(filter);
  /** Bumped when the filter changes; results of older requests are dropped. */
  const generation = useRef(0);
  /** Bumped when loaded pages are dropped; an in-flight next page no longer fits. */
  const shape = useRef(0);
  /** Counts library versions; a page with an older stamp is stale. */
  const stamp = useRef(0);
  const visible = useRef({ first: 0, last: 0 });
  const loadingMore = useRef(false);
  const refreshing = useRef(false);
  const refreshWanted = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastRefresh = useRef(0);
  const loadMoreRef = useRef<() => void>(() => undefined);
  const scheduleRef = useRef<() => void>(() => undefined);

  const publish = useCallback(() => {
    const { assets, total, pages, next } = store.current;
    setView({ assets, total, hasMore: pages.length === 0 || next !== null });
  }, []);

  const onScreen = (page: Page) =>
    page.offset <= visible.current.last && page.offset + page.length > visible.current.first;

  const loadMore = useCallback(() => {
    const { next, pages } = store.current;
    if (loadingMore.current || next === null || pages.length === 0) return;
    loadingMore.current = true;
    const request = generation.current;
    const layout = shape.current;
    const readAt = stamp.current;
    const current = () => request === generation.current && layout === shape.current;
    setBusy(true);
    setError(null);
    void api.assets(currentFilter.current, next)
      .then((page) => {
        if (!current()) return;
        const state = store.current;
        state.pages.push({ after: next, offset: state.assets.length, length: page.assets.length, stamp: readAt });
        state.assets = [...state.assets, ...page.assets];
        state.next = page.next;
        publish();
      })
      .catch((reason: unknown) => {
        if (current()) setError(errorMessage(reason));
      })
      .finally(() => {
        if (current()) {
          loadingMore.current = false;
          setBusy(false);
        }
      });
  }, [publish]);
  useEffect(() => { loadMoreRef.current = loadMore; }, [loadMore]);

  /** Read the first page and the pages on screen again. */
  const refresh = useCallback(async () => {
    const request = generation.current;
    const readAt = stamp.current;
    const initial = store.current.pages.length === 0;
    const targets = initial ? [0]
      : store.current.pages.flatMap((page, index) => (index === 0 || onScreen(page) ? [index] : []));
    try {
      for (const index of targets) {
        const before = store.current.pages[index];
        if (!initial && before === undefined) break;
        const fresh = await api.assets(currentFilter.current, before?.after ?? null);
        if (request !== generation.current) return;
        const state = store.current;
        if (index === 0) state.total = fresh.total ?? null;
        const page = state.pages[index];
        if (page === undefined) {
          if (index !== 0) break;
          state.pages = [{ after: null, offset: 0, length: fresh.assets.length, stamp: readAt }];
          state.assets = fresh.assets;
          state.next = fresh.next;
          break;
        }
        // The first page is always read for the total, but only replaces
        // tiles when it is on screen.
        if (index === 0 && !onScreen(page) && state.assets.length > 0) continue;
        const loaded = state.assets.slice(page.offset, page.offset + page.length);
        const unchanged = fresh.assets.length === loaded.length
          && fresh.assets.every((asset, at) => asset.id === loaded[at]?.id);
        const last = index === state.pages.length - 1;
        if (unchanged) {
          page.stamp = readAt;
          if (last) state.next = fresh.next;
          if (!fresh.assets.every((asset, at) => sameTile(asset, loaded[at] as AssetTileDto))) {
            state.assets = [
              ...state.assets.slice(0, page.offset),
              ...fresh.assets.map((asset, at) => (sameTile(asset, loaded[at] as AssetTileDto) ? loaded[at] as AssetTileDto : asset)),
              ...state.assets.slice(page.offset + page.length),
            ];
          }
          continue;
        }
        // Images were added or removed inside this page: later pages no
        // longer follow on from it, so drop them and page forward again.
        const wasLoadingMore = loadingMore.current;
        shape.current += 1;
        loadingMore.current = false;
        state.assets = [...state.assets.slice(0, page.offset), ...fresh.assets];
        state.pages = state.pages.slice(0, index + 1);
        page.length = fresh.assets.length;
        page.stamp = readAt;
        state.next = fresh.next;
        publish();
        if (wasLoadingMore) loadMoreRef.current();
        else setBusy(false);
        return;
      }
      publish();
      if (initial) setBusy(false);
    } catch (reason) {
      if (request !== generation.current) return;
      setError(errorMessage(reason));
      if (initial) setBusy(false);
    }
  }, [publish]);

  /** Refresh soon: at most once per interval, and never two at a time. */
  const schedule = useCallback(() => {
    if (refreshing.current) {
      refreshWanted.current = true;
      return;
    }
    if (timer.current !== null) return;
    const wait = Math.max(0, lastRefresh.current + REFRESH_INTERVAL_MS - Date.now());
    timer.current = setTimeout(() => {
      timer.current = null;
      lastRefresh.current = Date.now();
      refreshing.current = true;
      void refresh().finally(() => {
        refreshing.current = false;
        if (refreshWanted.current) {
          refreshWanted.current = false;
          scheduleRef.current();
        }
      });
    }, wait);
  }, [refresh]);
  useEffect(() => { scheduleRef.current = schedule; }, [schedule]);

  // A new filter starts over from an empty list.
  useEffect(() => {
    currentFilter.current = filter;
    generation.current += 1;
    shape.current += 1;
    store.current = emptyStore();
    visible.current = { first: 0, last: 0 };
    loadingMore.current = false;
    lastRefresh.current = 0;
    if (timer.current !== null) {
      clearTimeout(timer.current);
      timer.current = null;
    }
    const reset = setTimeout(() => {
      setView({ assets: [], total: null, hasMore: true });
      setBusy(true);
      setError(null);
    }, 0);
    schedule();
    return () => clearTimeout(reset);
  }, [filter, schedule]);

  useEffect(() => {
    stamp.current += 1;
    schedule();
  }, [version, schedule]);

  useEffect(() => () => {
    generation.current += 1;
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  }, []);

  const onVisibleRange = useCallback((first: number, last: number) => {
    visible.current = { first, last };
    if (store.current.pages.some((page) => page.stamp !== stamp.current && onScreen(page))) schedule();
  }, [schedule]);

  return { ...view, loadMore, onVisibleRange, loading: busy, error };
}
