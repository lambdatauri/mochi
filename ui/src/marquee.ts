/**
 * Rubber-band (marquee) selection over the library grid. Hit testing uses the
 * grid's fixed layout rather than the DOM, since off-screen rows of the
 * virtualized grid are not rendered.
 */
export type Point = { x: number; y: number };
export type Rect = { left: number; top: number; right: number; bottom: number };

export type GridGeometry = {
  columns: number;
  /** Tile width in CSS pixels. */
  tileWidth: number;
  /** Tile height, image plus caption, in CSS pixels. */
  tileHeight: number;
  gap: number;
  /** Tiles laid out; later rows hold only placeholders. */
  count: number;
};

export function rectFrom(a: Point, b: Point): Rect {
  return { left: Math.min(a.x, b.x), top: Math.min(a.y, b.y), right: Math.max(a.x, b.x), bottom: Math.max(a.y, b.y) };
}

/** Indices, in grid order, of tiles the rectangle (in content coordinates) touches. */
export function tilesInRect(rect: Rect, grid: GridGeometry): number[] {
  const { columns, tileWidth, tileHeight, gap, count } = grid;
  if (count <= 0 || columns <= 0) return [];
  const stepX = tileWidth + gap;
  const stepY = tileHeight + gap;
  const firstColumn = Math.max(0, Math.floor(rect.left / stepX));
  const lastColumn = Math.min(columns - 1, Math.floor(rect.right / stepX));
  const firstRow = Math.max(0, Math.floor(rect.top / stepY));
  const lastRow = Math.min(Math.ceil(count / columns) - 1, Math.floor(rect.bottom / stepY));
  const hits: number[] = [];
  for (let row = firstRow; row <= lastRow; row++) {
    // A rectangle lying wholly in the gap below a row does not touch it.
    if (rect.top > row * stepY + tileHeight) continue;
    for (let column = firstColumn; column <= lastColumn; column++) {
      if (rect.left > column * stepX + tileWidth) continue;
      const index = row * columns + column;
      if (index < count) hits.push(index);
    }
  }
  return hits;
}

/** The selection a marquee leaves: its tiles, added to `base` when extending. */
export function marqueeSelection(base: ReadonlySet<string>, hits: readonly string[],
  additive: boolean): Set<string> {
  const next = new Set(additive ? base : []);
  for (const id of hits) next.add(id);
  return next;
}
