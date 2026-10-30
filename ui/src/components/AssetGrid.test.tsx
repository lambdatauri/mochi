import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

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

it("opens a tile's right-click menu, moves through it with arrows, and closes on Escape", async () => {
  const chosen = vi.fn();
  render(<AssetGrid assets={assets} hasMore={false} loadMore={() => undefined} onOpen={() => undefined}
    contextMenu={(asset) => [
      { label: "Open details", onSelect: () => chosen("open", asset.id) },
      { label: "Analyze image", onSelect: () => chosen("analyze", asset.id) },
    ]} />);
  fireEvent.contextMenu(screen.getByTitle("IMG_3.CR2"), { clientX: 40, clientY: 50 });
  const menu = screen.getByRole("menu");
  expect(screen.getByRole("menuitem", { name: "Open details" })).toHaveFocus();
  const user = userEvent.setup();
  await user.keyboard("{ArrowDown}");
  expect(screen.getByRole("menuitem", { name: "Analyze image" })).toHaveFocus();
  await user.keyboard("{Escape}");
  expect(menu).not.toBeInTheDocument();
  expect(chosen).not.toHaveBeenCalled();

  fireEvent.contextMenu(screen.getByTitle("IMG_5.CR2"), { clientX: 40, clientY: 50 });
  await user.click(screen.getByRole("menuitem", { name: "Analyze image" }));
  expect(chosen).toHaveBeenCalledWith("analyze", "a5");
  expect(screen.queryByRole("menu")).not.toBeInTheDocument();
});

it("keeps the browser's own menu where no menu is given", () => {
  render(<AssetGrid assets={assets} hasMore={false} loadMore={() => undefined} onOpen={() => undefined} />);
  const shown = fireEvent.contextMenu(screen.getByTitle("IMG_1.CR2"));
  expect(shown).toBe(true);
  expect(screen.queryByRole("menu")).not.toBeInTheDocument();
});
