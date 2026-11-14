import type { WorkspaceProjection, WorkspaceRect } from "./types";

/** How close (px) a resized window's edge must come to a guide before it catches it. */
export const RESIZE_SNAP_DISTANCE = 8;

export interface ResizeSnap {
  /** The edge coordinate to use: the guide's when it caught one, else the raw value. */
  value: number;
  /** The guide's coordinate when the edge caught one, else null. */
  guide: number | null;
}

export interface ResizeSnapLines {
  x: number[];
  y: number[];
}

/** Adds a region's near edge, thirds, half and far edge, in that order. */
function addRegion(lines: number[], start: number, length: number): void {
  lines.push(start, start + length / 3, start + length / 2, start + (length * 2) / 3, start + length);
}

/**
 * The guide lines a Canvas resize catches (0.0.1 test #153): the Canvas's own edges, halves and
 * thirds, and every other window's edges, halves and thirds. Lines at the edge the drag starts
 * from are left out: a neighbour sharing that edge would otherwise catch the pointer at every
 * pixel and the guide would never leave it.
 */
export function resizeSnapLines(
  projection: WorkspaceProjection,
  bounds: WorkspaceRect,
  exclude: ReadonlySet<string>,
  startEdges: { x?: number; y?: number } = {},
): ResizeSnapLines {
  const x: number[] = [];
  const y: number[] = [];
  addRegion(x, bounds.x, bounds.width);
  addRegion(y, bounds.y, bounds.height);
  for (const [id, rect] of projection.rects) {
    if (exclude.has(id)) continue;
    addRegion(x, rect.x, rect.width);
    addRegion(y, rect.y, rect.height);
  }
  const keep = (lines: number[], start: number | undefined) => [...new Set(lines)]
    .filter(line => start === undefined || Math.abs(line - start) > .5);
  return { x: keep(x, startEdges.x), y: keep(y, startEdges.y) };
}

/** The nearest guide within `distance` px, or the raw value and no guide. */
export function snapEdge(value: number, lines: readonly number[], distance = RESIZE_SNAP_DISTANCE): ResizeSnap {
  let best: number | null = null;
  for (const line of lines) {
    if (Math.abs(line - value) > distance) continue;
    if (best === null || Math.abs(line - value) < Math.abs(best - value)) best = line;
  }
  return best === null ? { value, guide: null } : { value: best, guide: best };
}
