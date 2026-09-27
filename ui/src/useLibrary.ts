import { useCallback, useEffect, useRef, useState } from "react";

import { api, errorMessage, PAGE_SIZE } from "./api";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";

const REREAD_INTERVAL_MS = 1500;

type Library = {
  assets: AssetTileDto[];
  /** Every matching image, known once the first page arrives. */
  total: number | null;
  hasMore: boolean;
  loadMore: () => void;
  loading: boolean;
  error: string | null;
};

/**
 * Keyset-paged library tiles. `version` changes when the library changes;
 * the loaded range is then re-read so tiles pick up new previews without
 * losing the scroll position.
 */
export function useLibrary(version: unknown, filter: LibraryFilterDto): Library {
  const [assets, setAssets] = useState<AssetTileDto[]>([]);
  const [total, setTotal] = useState<number | null>(null);
  const [next, setNext] = useState<CursorDto | null>(null);
  const [hasMore, setHasMore] = useState(true);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const loading = useRef(false);
  const loaded = useRef(0);
  const lastRead = useRef(0);
  const generation = useRef(0);
  const previousFilter = useRef(filter);

  const fetchPage = useCallback((cursor: CursorDto | null) =>
    api.assets(filter, cursor), [filter]);

  const loadMore = useCallback(() => {
    if (loading.current || !hasMore || next === null) return;
    loading.current = true;
    const request = generation.current;
    setBusy(true);
    setError(null);
    void fetchPage(next)
      .then((page) => {
        if (request !== generation.current) return;
        setAssets((current) => [...current, ...page.assets]);
        loaded.current += page.assets.length;
        setNext(page.next);
        setHasMore(page.next !== null);
      })
      .catch((reason: unknown) => {
        if (request === generation.current) setError(errorMessage(reason));
      })
      .finally(() => {
        if (request === generation.current) {
          loading.current = false;
          setBusy(false);
        }
      });
  }, [hasMore, next, fetchPage]);

  useEffect(() => {
    let cancelled = false;
    const request = ++generation.current;
    const filterChanged = previousFilter.current !== filter;
    if (filterChanged) {
      previousFilter.current = filter;
      loaded.current = 0;
      lastRead.current = 0;
    }
    loading.current = true;
    const reread = async () => {
      if (filterChanged) {
        setAssets([]);
        setTotal(null);
        setNext(null);
        setHasMore(true);
      }
      setBusy(true);
      setError(null);
      try {
        const wanted = Math.max(loaded.current, PAGE_SIZE);
        const fresh: AssetTileDto[] = [];
        let cursor: CursorDto | null = null;
        let more = true;
        let count: number | null = null;
        while (more && fresh.length < wanted) {
          const page = await fetchPage(cursor);
          if (cursor === null) count = page.total ?? null;
          fresh.push(...page.assets);
          cursor = page.next;
          more = page.next !== null;
        }
        if (cancelled || request !== generation.current) return;
        setAssets(fresh);
        setTotal(count);
        loaded.current = fresh.length;
        setNext(cursor);
        setHasMore(more);
      } catch (reason) {
        if (!cancelled && request === generation.current) setError(errorMessage(reason));
      } finally {
        if (request === generation.current) {
          loading.current = false;
          setBusy(false);
        }
      }
    };
    // At most one re-read per interval while indexing streams changes.
    const wait = Math.max(0, lastRead.current + REREAD_INTERVAL_MS - Date.now());
    const timer = setTimeout(() => {
      lastRead.current = Date.now();
      void reread();
    }, wait);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [version, filter, fetchPage]);

  return { assets, total, hasMore, loadMore, loading: busy, error };
}
