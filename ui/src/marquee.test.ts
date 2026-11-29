import { marqueeSelection, rectFrom, tilesInRect } from "./marquee";

// 3 columns of 100 x 130 tiles with 10 px gaps: columns start at 0, 110, 220;
// rows at 0, 140, 280.
const grid = { columns: 3, tileWidth: 100, tileHeight: 130, gap: 10, count: 8 };

it("normalizes a rectangle dragged in any direction", () => {
  expect(rectFrom({ x: 50, y: 90 }, { x: 10, y: 20 })).toEqual({ left: 10, top: 20, right: 50, bottom: 90 });
});

it("hits every tile the rectangle touches, in grid order", () => {
  expect(tilesInRect({ left: 50, top: 50, right: 150, bottom: 200 }, grid)).toEqual([0, 1, 3, 4]);
  expect(tilesInRect({ left: 0, top: 0, right: 1000, bottom: 1000 }, grid)).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
});

it("ignores rectangles lying wholly in a gap or past the last tile", () => {
  expect(tilesInRect({ left: 102, top: 10, right: 108, bottom: 60 }, grid)).toEqual([]);
  expect(tilesInRect({ left: 10, top: 132, right: 60, bottom: 138 }, grid)).toEqual([]);
  // Row 2 holds tiles 6 and 7 only.
  expect(tilesInRect({ left: 230, top: 290, right: 300, bottom: 300 }, grid)).toEqual([]);
  expect(tilesInRect({ left: 0, top: 0, right: 10, bottom: 10 }, { ...grid, count: 0 })).toEqual([]);
});

it("replaces the selection unless extending it", () => {
  const base = new Set(["a", "b"]);
  expect([...marqueeSelection(base, ["c"], false)]).toEqual(["c"]);
  expect([...marqueeSelection(base, ["b", "c"], true)]).toEqual(["a", "b", "c"]);
  expect([...base]).toEqual(["a", "b"]);
});
