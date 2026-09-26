import { applyClick, emptySelection, type SelectionState } from "./selection";

const ids = ["a", "b", "c", "d", "e"];
const selected = (state: { selected: ReadonlySet<string> }) => [...state.selected].sort();

it("toggles one photo and moves the anchor", () => {
  const one = applyClick(emptySelection(), ids, "b", { shift: false });
  expect(selected(one)).toEqual(["b"]);
  expect(one.anchor).toBe("b");
  const off = applyClick(one, ids, "b", { shift: false });
  expect(selected(off)).toEqual([]);
  expect(off.anchor).toBe("b");
  expect(off.anchorSelected).toBe(false);
});

it("keeps other photos when toggling one that is already selected", () => {
  let state = applyClick(emptySelection(), ids, "a", { shift: false });
  state = applyClick(state, ids, "c", { shift: false });
  state = applyClick(state, ids, "e", { shift: false });
  state = applyClick(state, ids, "c", { shift: false });
  expect(selected(state)).toEqual(["a", "e"]);
});

it("selects a range from the anchor in either direction", () => {
  const anchored = applyClick(emptySelection(), ids, "d", { shift: false });
  expect(selected(applyClick(anchored, ids, "b", { shift: true }))).toEqual(["b", "c", "d"]);
  expect(selected(applyClick(anchored, ids, "e", { shift: true }))).toEqual(["d", "e"]);
});

it("deselects a range when the anchor click deselected", () => {
  let state: SelectionState = { ...emptySelection(), selected: new Set(ids) };
  state = applyClick(state, ids, "b", { shift: false });
  state = applyClick(state, ids, "d", { shift: true });
  expect(selected(state)).toEqual(["a", "e"]);
});

it("leaves photos outside the range alone and keeps the anchor for repeated shift clicks", () => {
  let state = applyClick(emptySelection(), ids, "a", { shift: false });
  state = applyClick(state, ids, "e", { shift: false });
  state = applyClick(state, ids, "b", { shift: true });
  expect(state.anchor).toBe("e");
  expect(selected(state)).toEqual(["a", "b", "c", "d", "e"]);
  const fresh = applyClick(applyClick(emptySelection(), ids, "c", { shift: false }), ids, "e", { shift: true });
  expect(selected(applyClick(fresh, ids, "d", { shift: true }))).toEqual(["c", "d", "e"]);
});

it("falls back to a plain toggle when the anchor is no longer loaded", () => {
  const state = { selected: new Set(["x"]), anchor: "x", anchorSelected: true };
  const next = applyClick(state, ids, "c", { shift: true });
  expect(selected(next)).toEqual(["c", "x"]);
  expect(next.anchor).toBe("c");
});
