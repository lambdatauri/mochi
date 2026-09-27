import { render } from "@testing-library/react";

import type { AssetTileDto } from "../bindings/AssetTileDto";
import { AssetGrid } from "./AssetGrid";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: () => Promise.reject(new Error("unused")),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 230,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ key: index, index, start: index * 230 })),
    measure: () => undefined,
  }),
}));

// Report a 1000 px wide scroller as soon as it is observed.
globalThis.ResizeObserver = class {
  callback: ResizeObserverCallback;
  constructor(callback: ResizeObserverCallback) { this.callback = callback; }
  observe() { this.callback([{ contentRect: { width: 1000 } } as ResizeObserverEntry], this as unknown as ResizeObserver); }
  unobserve() {}
  disconnect() {}
};

const assets: AssetTileDto[] = Array.from({ length: 12 }, (_, index) => ({
  id: `a${index}`, name: `IMG_${index}.CR2`, displayPath: `IMG_${index}.CR2`, fileCopies: 1,
  online: true, preview: "failed", orphaned: false,
}));

const columns = (tileSize?: number) => {
  const { container, unmount } = render(<AssetGrid assets={assets} hasMore={false}
    loadMore={() => undefined} onOpen={() => undefined} {...(tileSize === undefined ? {} : { tileSize })} />);
  const count = container.querySelector(".grid-row")?.children.length;
  const tile = (container.querySelector(".grid-scroller") as HTMLElement).style.getPropertyValue("--tile");
  unmount();
  return { count, tile };
};

it("fits as many tiles per row as the tile size allows", () => {
  expect(columns()).toEqual({ count: 5, tile: "188px" });
  expect(columns(120)).toEqual({ count: 7, tile: "120px" });
  expect(columns(320)).toEqual({ count: 3, tile: "320px" });
});

it("sizes the scroll range to every matching image and pages toward placeholders", () => {
  const loadMore = vi.fn();
  const { container, rerender } = render(<AssetGrid assets={assets} total={1000} hasMore
    loadMore={loadMore} onOpen={() => undefined} />);
  // 1000 images at 5 per row; the thumb no longer shrinks as pages arrive.
  const range = container.querySelector(".grid-scroller > div") as HTMLElement;
  expect(range.style.height).toBe(`${200 * 230}px`);
  expect(container.querySelectorAll(".tile.placeholder")).toHaveLength((200 - 3) * 5);
  expect(loadMore).toHaveBeenCalled();

  // After the last page the loaded tiles win over a stale count.
  rerender(<AssetGrid assets={assets} total={1000} hasMore={false}
    loadMore={loadMore} onOpen={() => undefined} />);
  expect(range.style.height).toBe(`${3 * 230}px`);
  expect(container.querySelectorAll(".tile.placeholder")).toHaveLength(0);
});
