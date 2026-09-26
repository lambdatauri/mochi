/**
 * Library multi-selection. A plain click toggles one photo and makes it the
 * anchor; a shift click gives every photo between the anchor and the clicked
 * one the state the anchor click left behind, so a range can be selected or
 * deselected. Photos outside the range are never touched.
 */
export type SelectionState = {
  selected: ReadonlySet<string>;
  anchor: string | null;
  /** Whether the last plain click selected (true) or deselected its photo. */
  anchorSelected: boolean;
};

export const emptySelection = (): SelectionState => ({ selected: new Set(), anchor: null, anchorSelected: true });

export function applyClick(state: SelectionState, ids: readonly string[], clicked: string,
  modifiers: { shift: boolean }): SelectionState {
  const next = new Set(state.selected);
  const start = state.anchor === null ? -1 : ids.indexOf(state.anchor);
  const end = ids.indexOf(clicked);
  if (modifiers.shift && start >= 0 && end >= 0) {
    for (let index = Math.min(start, end); index <= Math.max(start, end); index++) {
      const id = ids[index];
      if (id === undefined) continue;
      if (state.anchorSelected) next.add(id); else next.delete(id);
    }
    return { ...state, selected: next };
  }
  const selecting = !next.has(clicked);
  if (selecting) next.add(clicked); else next.delete(clicked);
  return { selected: next, anchor: clicked, anchorSelected: selecting };
}
