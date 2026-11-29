# ADR 0041: Order the Library by capture time and add marquee selection

Status: accepted for implementation (owner request, 2026-11-29). Built and tested on Linux. Amends plan §3.1 and §7.3 and the ordering decision of ADR 0034.

## Context

The Library listed images in discovery order, `(discovered_at, id)`. Discovery walks folders by name, so the grid read as sorted by file name, which is rarely how photographers look for a picture. The Processed section was already ordered by capture time (ADR 0034).

Selecting many photos needed a click per photo or a Shift-click range from an anchor.

## Decision

- **Ordering.** Every filtered library page (Library, Processed, and **Show in Library** for a group or orphans) is ordered by `content_assets.taken_at` descending, then id descending, with keyset pagination on `(taken_at, id)`. `taken_at` is the capture time, or the original's modification time until the capture time is read (ADR 0034). The existing `content_assets_kind_taken` index serves the Library as it does the Processed section, so no migration is needed. The unfiltered `browse_assets` read keeps discovery order; it is not used by the Library view.
- **Marquee selection.** In the Library and Processed grids, pressing the primary button and dragging more than 4 px draws a selection rectangle. The tiles it touches become the selection; with Shift held when the drag starts they are added to the existing selection. The selection updates live while dragging, the grid scrolls when the pointer nears its top or bottom edge, and the click that ends a drag does not open a tile. A press without movement remains a click. Hit testing uses the grid's fixed tile geometry, not the DOM, because the grid is virtualized; only loaded tiles can be selected, as with **Select all loaded**. A marquee clears the Shift-click anchor.

## Consequences

- An image's position moves once its capture time is read, as already described for the Processed section; a keyset page loaded before that may skip or repeat that one image until the visible pages refresh.
- Camera-clock capture times and UTC modification times are mixed in one order, so images without EXIF can sort a few hours away from their local time.
- Dragging a tile no longer has any other meaning in these grids; a future drag-and-drop of tiles (for example onto a group) would need a different gesture or a modifier.
