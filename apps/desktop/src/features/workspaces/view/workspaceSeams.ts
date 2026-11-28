import type { CutSide } from "../../../shared/ui/geometry/cutCornerPath";
import type { WorkspaceRect } from "../model/types";

export interface WorkspaceSeam {
  /** `x` draws a vertical line (a column boundary), `y` a horizontal one. */
  axis: "x" | "y";
  /** The line's centre. */
  x: number;
  y: number;
  length: number;
  /** One of the two panes is the focused one: the seam takes the focus line. */
  focused: boolean;
}

interface WorkspaceEdges {
  seams: WorkspaceSeam[];
  /** Sides a neighbouring pane shares; that pane and this one leave them to the seam. */
  hidden: Map<string, ReadonlySet<CutSide>>;
}

const EPSILON = 0.5;

/**
 * The shared edges of tiled Canvas panes: one seam line in each gap, and the
 * facing sides each pane must not draw again. Floating windows take no part.
 */
export function workspaceEdges(
  rects: ReadonlyMap<string, WorkspaceRect>,
  floatingIds: ReadonlySet<string>,
  gap: number,
  focusedId: string | null,
): WorkspaceEdges {
  const hidden = new Map<string, Set<CutSide>>();
  const ids = [...rects.keys()].filter((id) => !floatingIds.has(id)).sort();
  for (const id of ids) hidden.set(id, new Set());
  const seams: WorkspaceSeam[] = [];
  const seen = new Set<string>();

  for (let index = 0; index < ids.length; index += 1) {
    const first = ids[index]!;
    const a = rects.get(first)!;
    for (let other = index + 1; other < ids.length; other += 1) {
      const second = ids[other]!;
      const b = rects.get(second)!;
      const overlapY = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
      const overlapX = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
      const focused = first === focusedId || second === focusedId;
      if (overlapY > EPSILON && Math.abs(a.x + a.width + gap - b.x) <= EPSILON) {
        hidden.get(first)!.add("right");
        hidden.get(second)!.add("left");
        addSeam(seams, seen, "x", a.x + a.width + gap / 2, Math.max(a.y, b.y), overlapY, focused);
      }
      if (overlapY > EPSILON && Math.abs(b.x + b.width + gap - a.x) <= EPSILON) {
        hidden.get(second)!.add("right");
        hidden.get(first)!.add("left");
        addSeam(seams, seen, "x", b.x + b.width + gap / 2, Math.max(a.y, b.y), overlapY, focused);
      }
      if (overlapX > EPSILON && Math.abs(a.y + a.height + gap - b.y) <= EPSILON) {
        hidden.get(first)!.add("bottom");
        hidden.get(second)!.add("top");
        addSeam(seams, seen, "y", Math.max(a.x, b.x), a.y + a.height + gap / 2, overlapX, focused);
      }
      if (overlapX > EPSILON && Math.abs(b.y + b.height + gap - a.y) <= EPSILON) {
        hidden.get(second)!.add("bottom");
        hidden.get(first)!.add("top");
        addSeam(seams, seen, "y", Math.max(a.x, b.x), b.y + b.height + gap / 2, overlapX, focused);
      }
    }
  }
  return { seams, hidden };
}

function addSeam(
  seams: WorkspaceSeam[],
  seen: Set<string>,
  axis: "x" | "y",
  x: number,
  y: number,
  length: number,
  focused: boolean,
): void {
  const key = `${axis}:${x.toFixed(2)}:${y.toFixed(2)}:${length.toFixed(2)}`;
  const existing = seen.has(key) ? seams.find((seam) => seamKey(seam) === key) : undefined;
  if (existing !== undefined) {
    if (focused) existing.focused = true;
    return;
  }
  seen.add(key);
  seams.push({ axis, x, y, length, focused });
}

function seamKey(seam: WorkspaceSeam): string {
  return `${seam.axis}:${seam.x.toFixed(2)}:${seam.y.toFixed(2)}:${seam.length.toFixed(2)}`;
}
