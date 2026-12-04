// Threshold's pixel bird: a clean, closed silhouette at each grid (a round head and body, a tail
// to the bottom-start, a two-part beak, one eye hole), never a stray flat line. The symbols' paths
// are runs of whole pixels; this reads them back into a grid and checks the shape.

import { describe, expect, it } from "vitest";

import { logoSymbols } from "./BrandMark";

function grid(size: number): boolean[][] {
  const path = /d="([^"]+)"/.exec(logoSymbols[`bird${size}`] ?? "")?.[1] ?? "";
  const cells = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  for (const [, x, y, w] of path.matchAll(/M(\d+) (\d+)h(\d+)v1h-\d+z/g)) {
    for (let i = 0; i < Number(w); i += 1) cells[Number(y)]![Number(x) + i] = true;
  }
  return cells;
}

function components(cells: boolean[][]): number {
  const size = cells.length;
  const seen = cells.map((row) => row.map(() => false));
  let count = 0;
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      if (!cells[y]![x] || seen[y]![x]) continue;
      count += 1;
      const stack: [number, number][] = [[x, y]];
      while (stack.length > 0) {
        const [cx, cy] = stack.pop()!;
        if (cx < 0 || cy < 0 || cx >= size || cy >= size || !cells[cy]![cx] || seen[cy]![cx]) continue;
        seen[cy]![cx] = true;
        stack.push([cx + 1, cy], [cx - 1, cy], [cx, cy + 1], [cx, cy - 1]);
      }
    }
  }
  return count;
}

describe.each([16, 24, 32])("the %i px Threshold bird", (size) => {
  const cells = grid(size);
  const rows = cells.map((row) => row.filter(Boolean).length);

  it("is one connected shape", () => {
    expect(components(cells)).toBe(1);
  });

  it("has a round head: rows widen from the crown to the middle", () => {
    const first = rows.findIndex((count) => count > 0);
    const widest = rows.indexOf(Math.max(...rows));
    // Above the beak (the first third of the bird), each row is at least as wide as the one above.
    const crown = first + Math.floor((size - first) / 4);
    for (let y = first + 1; y <= crown; y += 1) expect(rows[y]!).toBeGreaterThanOrEqual(rows[y - 1]!);
    expect(rows[first]!).toBeLessThan(rows[widest]! / 2);
  });

  it("tapers to a tail at the bottom start, with no flat run along the bottom", () => {
    const last = rows.map((count) => count > 0).lastIndexOf(true);
    expect(rows[last]!).toBeLessThanOrEqual(Math.max(2, Math.round(size / 10)));
    // The bottom row sits at the start edge: the tail points away from the beak.
    expect(cells[last]!.indexOf(true)).toBeLessThanOrEqual(1);
    // Below the beak, no row is longer than the one above it by more than a pixel.
    for (let y = Math.ceil(size * 0.7); y <= last; y += 1) expect(rows[y]!).toBeLessThanOrEqual(rows[y - 1]! + 1);
  });

  it("reaches out to the end edge with a beak, higher than the tail", () => {
    const beakRows = cells.map((row, y) => (row.lastIndexOf(true) >= size - 3 ? y : -1)).filter((y) => y >= 0);
    expect(beakRows.length).toBeGreaterThan(0);
    expect(Math.max(...beakRows)).toBeLessThan(size * 0.7);
  });

  it("has an eye hole inside the head", () => {
    const filledOn = (x: number, y: number, dx: number, dy: number): boolean => {
      for (let cx = x + dx, cy = y + dy; cx >= 0 && cy >= 0 && cx < size && cy < size; cx += dx, cy += dy) {
        if (cells[cy]![cx]) return true;
      }
      return false;
    };
    let holes = 0;
    for (let y = 0; y < size; y += 1) {
      for (let x = 0; x < size; x += 1) {
        if (!cells[y]![x] && filledOn(x, y, 1, 0) && filledOn(x, y, -1, 0) && filledOn(x, y, 0, 1) && filledOn(x, y, 0, -1)) holes += 1;
      }
    }
    expect(holes).toBeGreaterThanOrEqual(1);
    expect(holes).toBeLessThanOrEqual(12);
  });
});
