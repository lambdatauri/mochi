import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AssetTileDto } from "../bindings/AssetTileDto";
import { applyLanguage } from "../i18n";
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

describe("marquee selection", () => {
  const drag = (scroller: HTMLElement, from: [number, number], to: [number, number], shiftKey = false) => {
    fireEvent.pointerDown(scroller, { button: 0, clientX: from[0], clientY: from[1], shiftKey });
    fireEvent.pointerMove(window, { clientX: (from[0] + to[0]) / 2, clientY: (from[1] + to[1]) / 2 });
    fireEvent.pointerMove(window, { clientX: to[0], clientY: to[1] });
    fireEvent.pointerUp(window, { clientX: to[0], clientY: to[1] });
  };
  const setup = (selectedIds: ReadonlySet<string>) => {
    const onMarqueeSelect = vi.fn();
    const onOpen = vi.fn();
    const { container } = render(<AssetGrid assets={assets} hasMore={false} loadMore={() => undefined}
      onOpen={onOpen} selectedIds={selectedIds} onMarqueeSelect={onMarqueeSelect} />);
    const scroller = container.querySelector(".grid-scroller") as HTMLElement;
    Object.defineProperty(scroller, "clientWidth", { value: 1000 });
    Object.defineProperty(scroller, "clientHeight", { value: 800 });
    return { scroller, onMarqueeSelect, onOpen };
  };

  // Default tiles are 188 px wide with 8 px gaps (5 per row) and 230 px rows.
  it("selects the tiles a dragged rectangle covers, replacing the selection", () => {
    const { scroller, onMarqueeSelect, onOpen } = setup(new Set(["a11"]));
    drag(scroller, [10, 10], [250, 300]);
    expect([...(onMarqueeSelect.mock.lastCall?.[0] as Set<string>)]).toEqual(["a0", "a1", "a5", "a6"]);
    fireEvent.click(screen.getByTitle("IMG_0.CR2"));
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("adds to the selection when Shift is held", () => {
    const { scroller, onMarqueeSelect } = setup(new Set(["a11"]));
    drag(scroller, [10, 10], [100, 100], true);
    expect([...(onMarqueeSelect.mock.lastCall?.[0] as Set<string>)]).toEqual(["a11", "a0"]);
  });

  it("treats a press without movement as a click", () => {
    const { scroller, onMarqueeSelect } = setup(new Set());
    drag(scroller, [10, 10], [11, 11]);
    expect(onMarqueeSelect).not.toHaveBeenCalled();
  });
});

it("renders thumbnail and selection labels in Spanish", () => {
  applyLanguage("es");
  render(<AssetGrid assets={assets.slice(0, 1)} hasMore={false} loadMore={() => undefined}
    onOpen={() => undefined} onToggleSelect={() => undefined} />);
  expect(screen.getByText("Sin vista previa")).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: "Seleccionar IMG_0.CR2" })).toBeInTheDocument();
});
