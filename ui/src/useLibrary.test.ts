import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { PAGE_SIZE } from "./api";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";
import { useLibrary } from "./useLibrary";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const tile = (index: number): AssetTileDto => ({
  id: `a${String(index).padStart(5, "0")}`, name: `IMG_${index}.CR2`, displayPath: `IMG_${index}.CR2`,
  fileCopies: 1, online: true, preview: "pending", orphaned: false,
});

/** The library the fake backend serves, in keyset order. */
let server: AssetTileDto[];
/** The `after` cursor of every `list_assets` call, `null` for the first page. */
let reads: (string | null)[];
/** When set, `list_assets` calls wait here until released. */
let gate: Promise<void> | null;

const filter = {} as LibraryFilterDto;

beforeEach(() => {
  vi.useFakeTimers();
  server = Array.from({ length: PAGE_SIZE * 3 + 10 }, (_, index) => tile(index));
  reads = [];
  gate = null;
  invoke.mockImplementation(async (command: string, args: { after: CursorDto | null }) => {
    if (command !== "list_assets") throw new Error(`unexpected ${command}`);
    reads.push(args.after?.assetId ?? null);
    if (gate !== null) await gate;
    const after = args.after?.assetId;
    const start = after === undefined ? 0 : server.findIndex((asset) => asset.id > after);
    const assets = start < 0 ? [] : server.slice(start, start + PAGE_SIZE);
    const last = assets.at(-1);
    const more = last !== undefined && server.at(-1) !== last;
    return {
      assets,
      next: more ? { discoveredAt: "t", takenAt: 0, assetId: last.id } : null,
      ...(args.after === null ? { total: server.length } : {}),
    };
  });
});

afterEach(() => vi.useRealTimers());

const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(2000); });

async function loaded(pages: number) {
  const hook = renderHook(({ version }) => useLibrary(version, filter), { initialProps: { version: 0 } });
  await settle();
  for (let page = 1; page < pages; page += 1) {
    act(() => hook.result.current.loadMore());
    await settle();
  }
  expect(hook.result.current.assets).toHaveLength(Math.min(pages * PAGE_SIZE, server.length));
  reads = [];
  return hook;
}

it("loads the first page and the total", async () => {
  const { result } = renderHook(() => useLibrary(0, filter));
  await settle();
  expect(result.current.assets).toHaveLength(PAGE_SIZE);
  expect(result.current.total).toBe(server.length);
  expect(result.current.hasMore).toBe(true);
  expect(result.current.loading).toBe(false);
});

it("re-reads only the first page and the pages on screen when the library changes", async () => {
  const hook = await loaded(3);
  act(() => hook.result.current.onVisibleRange(PAGE_SIZE * 2 + 10, PAGE_SIZE * 2 + 40));
  const target = PAGE_SIZE * 2 + 20;
  server[target] = { ...tile(target), preview: "ready" };
  server[5] = { ...tile(5), preview: "ready" };
  const before = hook.result.current.assets;

  hook.rerender({ version: 1 });
  await settle();

  expect(reads).toEqual([null, tile(PAGE_SIZE * 2 - 1).id]);
  const after = hook.result.current.assets;
  expect(after).toHaveLength(PAGE_SIZE * 3);
  expect(after[target]?.preview).toBe("ready");
  // The first page is off screen: read for the total, tiles left alone.
  expect(after[5]?.preview).toBe("pending");
  // Unchanged tiles keep their identity.
  expect(after[target + 1]).toBe(before[target + 1]);
});

it("refreshes a stale page once it scrolls into view", async () => {
  const hook = await loaded(3);
  act(() => hook.result.current.onVisibleRange(PAGE_SIZE * 2, PAGE_SIZE * 2 + 30));
  server[PAGE_SIZE + 3] = { ...tile(PAGE_SIZE + 3), preview: "ready" };
  hook.rerender({ version: 1 });
  await settle();
  expect(hook.result.current.assets[PAGE_SIZE + 3]?.preview).toBe("pending");
  reads = [];

  act(() => hook.result.current.onVisibleRange(PAGE_SIZE, PAGE_SIZE + 30));
  await settle();

  expect(reads).toEqual([null, tile(PAGE_SIZE - 1).id]);
  expect(hook.result.current.assets[PAGE_SIZE + 3]?.preview).toBe("ready");

  // Now up to date: scrolling within it reads nothing more.
  reads = [];
  act(() => hook.result.current.onVisibleRange(PAGE_SIZE + 10, PAGE_SIZE + 40));
  await settle();
  expect(reads).toEqual([]);
});

it("keeps a slow refresh when the library changes again meanwhile, and runs one more after it", async () => {
  const hook = await loaded(1);
  server[3] = { ...tile(3), preview: "ready" };
  let release = () => {};
  gate = new Promise((resolve) => { release = resolve; });

  hook.rerender({ version: 1 });
  await settle();
  expect(reads).toEqual([null]);
  // More changes arrive while the read is still in flight: no extra reads pile up.
  hook.rerender({ version: 2 });
  hook.rerender({ version: 3 });
  await settle();
  expect(reads).toEqual([null]);

  server[4] = { ...tile(4), preview: "ready" };
  gate = null;
  release();
  await settle();

  expect(hook.result.current.assets[3]?.preview).toBe("ready");
  expect(hook.result.current.assets[4]?.preview).toBe("ready");
  expect(reads).toEqual([null, null]);
  // Paging is not blocked by the refreshes.
  act(() => hook.result.current.loadMore());
  await settle();
  expect(hook.result.current.assets).toHaveLength(PAGE_SIZE * 2);
});

it("drops later pages when images were removed from a page on screen", async () => {
  const hook = await loaded(3);
  act(() => hook.result.current.onVisibleRange(PAGE_SIZE + 10, PAGE_SIZE + 40));
  server.splice(PAGE_SIZE + 20, 1);

  hook.rerender({ version: 1 });
  await settle();

  const { assets, total, hasMore } = hook.result.current;
  expect(assets).toHaveLength(PAGE_SIZE * 2);
  expect(assets.map((asset) => asset.id)).toEqual(server.slice(0, PAGE_SIZE * 2).map((asset) => asset.id));
  expect(total).toBe(server.length);
  expect(hasMore).toBe(true);

  act(() => hook.result.current.loadMore());
  await settle();
  expect(hook.result.current.assets.map((asset) => asset.id))
    .toEqual(server.slice(0, PAGE_SIZE * 3).map((asset) => asset.id));
});

it("picks up images appended to the last page", async () => {
  server = server.slice(0, 50);
  const hook = await loaded(1);
  expect(hook.result.current.hasMore).toBe(false);
  act(() => hook.result.current.onVisibleRange(0, 49));
  server.push(tile(50), tile(51));

  hook.rerender({ version: 1 });
  await settle();

  expect(hook.result.current.assets).toHaveLength(52);
  expect(hook.result.current.total).toBe(52);
});

it("starts over when the filter changes", async () => {
  const hook = renderHook(({ current }) => useLibrary(0, current), { initialProps: { current: filter } });
  await settle();
  act(() => hook.result.current.loadMore());
  await settle();
  expect(hook.result.current.assets).toHaveLength(PAGE_SIZE * 2);
  reads = [];

  hook.rerender({ current: { ...filter } });
  await settle();

  expect(reads).toEqual([null]);
  expect(hook.result.current.assets).toHaveLength(PAGE_SIZE);
});
