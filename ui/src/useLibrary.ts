import { useCallback, useEffect, useRef, useState } from "react";

import { api, PAGE_SIZE } from "./api";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { CursorDto } from "./bindings/CursorDto";

const REREAD_INTERVAL_MS = 1500;

type Library = {
  assets: AssetTileDto[];
  hasMore: boolean;
  loadMore: () => void;
};

/**
 * Keyset-paged library tiles. `version` changes when the library changes;
 * the loaded range is then re-read so tiles pick up new previews without
 * losing the scroll position.
 */
export function useLibrary(version: unknown): Library {
  const [assets, setAssets] = useState<AssetTileDto[]>([]);
  const [next, setNext] = useState<CursorDto | null>(null);
  const [hasMore, setHasMore] = useState(true);
  const loading = useRef(false);
  const loaded = useRef(0);
  const lastRead = useRef(0);

  const loadMore = useCallback(() => {
    if (loading.current || !hasMore) return;
    loading.current = true;
    void api
      .assets(next)
      .then((page) => {
        setAssets((current) => [...current, ...page.assets]);
        loaded.current += page.assets.length;
        setNext(page.next);
        setHasMore(page.next !== null);
      })
      .finally(() => {
        loading.current = false;
      });
  }, [hasMore, next]);

  useEffect(() => {
    let cancelled = false;
    const reread = async () => {
      if (loading.current) return;
      loading.current = true;
      try {
        const wanted = Math.max(loaded.current, PAGE_SIZE);
        const fresh: AssetTileDto[] = [];
        let cursor: CursorDto | null = null;
        let more = true;
        while (more && fresh.length < wanted) {
          const page = await api.assets(cursor);
          fresh.push(...page.assets);
          cursor = page.next;
          more = page.next !== null;
        }
        if (cancelled) return;
        setAssets(fresh);
        loaded.current = fresh.length;
        setNext(cursor);
        setHasMore(more);
      } finally {
        loading.current = false;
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
  }, [version]);

  return { assets, hasMore, loadMore };
}
