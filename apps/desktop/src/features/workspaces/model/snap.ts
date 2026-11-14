import type { WorkspaceProjection, WorkspaceRect } from "./types";

/** How close (px) a resized window's edge must come to a guide before it catches it. */
export const RESIZE_SNAP_DISTANCE = 8;

/** Which side of a window a resize drags. */
export type ResizeEdge = "leading" | "trailing";

export interface ResizeSnap {
  /** The edge coordinate to use: the guide's when it caught one, else the raw value. */
  value: number;
  /** The guide's coordinate when the edge caught one, else null. */
  guide: number | null;
}

export interface ResizeSnapRelease extends ResizeSnap {
  /** Whether the drag's start line is offered from the next frame on. */
  released: boolean;
}

export interface ResizeSnapLines {
  x: number[];
  y: number[];
}

/**
 * Adds the equal-window edges at a region's thirds and half for the side being dragged
 * (0.0.1 test #153): a trailing edge sits one gap before the fraction line, a leading edge on it.
 */
function addFractions(lines: number[], start: number, length: number, gap: number, edge: ResizeEdge): void {
  for (const fraction of [1 / 3, 1 / 2, 2 / 3]) {
    lines.push(start + fraction * (length + gap) - (edge === "trailing" ? gap : 0));
  }
}

/**
 * The guide lines a Canvas resize catches (0.0.1 test #153): for each axis being resized, the
 * Canvas's near or far edge and every other window's matching edges, plus the equal-window
 * fractions of the Canvas and of every other window. A trailing edge catches a window one gap
 * behind its leading edge; a leading edge catches one gap past its trailing edge.
 */
export function resizeSnapLines(
  projection: WorkspaceProjection,
  bounds: WorkspaceRect,
  gap: number,
  edges: { x?: ResizeEdge; y?: ResizeEdge },
  exclude: ReadonlySet<string> = new Set(),
): ResizeSnapLines {
  const x: number[] = [], y: number[] = [];
  if (edges.x) {
    addFractions(x, bounds.x, bounds.width, gap, edges.x);
    x.push(edges.x === "trailing" ? bounds.x + bounds.width : bounds.x);
    for (const [id, rect] of projection.rects) {
      if (exclude.has(id)) continue;
      addFractions(x, rect.x, rect.width, gap, edges.x);
      if (edges.x === "trailing") x.push(rect.x + rect.width, rect.x - gap);
      else x.push(rect.x, rect.x + rect.width + gap);
    }
  }
  if (edges.y) {
    addFractions(y, bounds.y, bounds.height, gap, edges.y);
    y.push(edges.y === "trailing" ? bounds.y + bounds.height : bounds.y);
    for (const [id, rect] of projection.rects) {
      if (exclude.has(id)) continue;
      addFractions(y, rect.y, rect.height, gap, edges.y);
      if (edges.y === "trailing") y.push(rect.y + rect.height, rect.y - gap);
      else y.push(rect.y, rect.y + rect.height + gap);
    }
  }
  return { x: [...new Set(x)], y: [...new Set(y)] };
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

/**
 * The guide a resize edge catches, with the start-line state for the next frame. The line where
 * the drag started is hidden until the raw edge has left the snap distance once, so a small drag
 * keeps moving with the pointer instead of catching its own edge; after that it is an ordinary
 * guide, so dragging back lands where the window started (0.0.1 test #153).
 */
export function snapResizeEdge(value: number, lines: readonly number[], start: number, released: boolean, distance = RESIZE_SNAP_DISTANCE): ResizeSnapRelease {
  const next = released || Math.abs(value - start) > distance;
  const candidates = next ? [start, ...lines] : lines.filter(line => Math.abs(line - start) > .5);
  return { ...snapEdge(value, candidates, distance), released: next };
}

/**
 * Where a caught edge draws its guide: the centre of the gap between the two windows, or the
 * Canvas's own edge when the caught edge is the Canvas boundary (0.0.1 test #153).
 */
export function snapGuidePosition(value: number, edge: ResizeEdge, near: number, far: number, gap: number): number {
  if (edge === "trailing") return Math.abs(value - far) <= .5 ? value : value + gap / 2;
  return Math.abs(value - near) <= .5 ? value : value - gap / 2;
}
