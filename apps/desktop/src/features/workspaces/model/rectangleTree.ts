import { MAX_WORKSPACE_WINDOWS, type WorkspaceNode, type WorkspaceRect } from "./types";

const EPSILON = .001;
const near = (a: number, b: number) => Math.abs(a - b) <= EPSILON;
const firstLeaf = (node: WorkspaceNode): string => typeof node === "string" ? node : firstLeaf(node.a);

/** Re-express an exact rectangular packing as a binary slicing tree; never move a rectangle to make it fit. */
export function rectangleTree(rectangles: ReadonlyMap<string, WorkspaceRect>, bounds: WorkspaceRect, gap: number): WorkspaceNode | null {
  if (rectangles.size === 0 || rectangles.size > MAX_WORKSPACE_WINDOWS) return null;
  function build(ids: string[], region: WorkspaceRect): WorkspaceNode | null {
    if (ids.length === 1) {
      const rect = rectangles.get(ids[0])!;
      return near(rect.x, region.x) && near(rect.y, region.y) && near(rect.width, region.width) && near(rect.height, region.height) ? ids[0] : null;
    }
    for (const axis of ["x", "y"] as const) {
      const start = axis === "x" ? region.x : region.y, extent = axis === "x" ? region.width : region.height;
      const endOf = (id: string) => { const rect = rectangles.get(id)!; return axis === "x" ? rect.x + rect.width : rect.y + rect.height; };
      const startOf = (id: string) => { const rect = rectangles.get(id)!; return axis === "x" ? rect.x : rect.y; };
      const cuts = [...new Set(ids.map(endOf))].sort((a, b) => a - b);
      for (const cut of cuts) {
        if (cut <= start + EPSILON || cut + gap >= start + extent - EPSILON) continue;
        const first = ids.filter(id => endOf(id) <= cut + EPSILON);
        const second = ids.filter(id => startOf(id) >= cut + gap - EPSILON);
        if (!first.length || !second.length || first.length + second.length !== ids.length) continue;
        const aRect = { ...region }, bRect = { ...region };
        if (axis === "x") { aRect.width = cut - start; bRect.x = cut + gap; bRect.width = start + extent - bRect.x; }
        else { aRect.height = cut - start; bRect.y = cut + gap; bRect.height = start + extent - bRect.y; }
        const a = build(first, aRect), b = build(second, bRect);
        if (a !== null && b !== null) return { id: `rect:${firstLeaf(a)}:${firstLeaf(b)}`, axis, ratio: (cut - start) / (extent - gap), a, b };
      }
    }
    return null;
  }
  return build([...rectangles.keys()], bounds);
}
