import type { Workspace, WorkspaceProjection, WorkspaceRect } from "../model/types";
import { pointInRect, type DropEdge, type WorkspaceDropTarget, type WorkspacePoint } from "./interactionModel";

export interface WorkspaceDropIntent {
  target: WorkspaceDropTarget;
  /** A visible guide anchor, latched only while this particular target remains engaged. */
  anchorRect: WorkspaceRect;
  zoneRect: WorkspaceRect;
}
interface PaneZone { edge: DropEdge; rect: WorkspaceRect; explicit: boolean }
const HYSTERESIS = 8;
const expand = (rect: WorkspaceRect, size: number): WorkspaceRect => ({ x: rect.x - size, y: rect.y - size, width: rect.width + size * 2, height: rect.height + size * 2 });
const clampPoint = (point: WorkspacePoint, rect: WorkspaceRect): WorkspacePoint => ({ x: Math.max(rect.x, Math.min(rect.x + rect.width, point.x)), y: Math.max(rect.y, Math.min(rect.y + rect.height, point.y)) });
const distance = (point: WorkspacePoint, rect: WorkspaceRect): number => { const clamped = clampPoint(point, rect); return Math.hypot(point.x - clamped.x, point.y - clamped.y); };
const usable = (rect: WorkspaceRect) => rect.width > 0 && rect.height > 0;

function paneZone(rect: WorkspaceRect, point: WorkspacePoint): PaneZone {
  const p = clampPoint(point, rect), terminal = Math.min(32, rect.height / 4), side = Math.min(32, rect.width / 4);
  // Full-width terminal strips make a lower corner unambiguously "below", not "left".
  if (p.y <= rect.y + terminal) return { edge: "top", rect: { ...rect, height: terminal }, explicit: true };
  if (p.y >= rect.y + rect.height - terminal) return { edge: "bottom", rect: { ...rect, y: rect.y + rect.height - terminal, height: terminal }, explicit: true };
  const middle = { ...rect, y: rect.y + terminal, height: rect.height - terminal * 2 };
  if (p.x <= rect.x + side) return { edge: "left", rect: { ...middle, width: side }, explicit: false };
  if (p.x >= rect.x + rect.width - side) return { edge: "right", rect: { ...middle, x: rect.x + rect.width - side, width: side }, explicit: false };
  const body = { ...rect, x: rect.x + side, width: rect.width - side * 2 };
  const width = Math.min(64, body.width), height = Math.min(48, middle.height);
  const swap = { x: rect.x + (rect.width - width) / 2, y: rect.y + (rect.height - height) / 2, width, height };
  if (pointInRect(p, swap)) return { edge: "center", rect: swap, explicit: true };
  const half = rect.height / 2;
  return p.y < rect.y + half
    ? { edge: "top", rect: { ...body, y: rect.y + terminal, height: half - terminal }, explicit: false }
    : { edge: "bottom", rect: { ...body, y: rect.y + half, height: half - terminal }, explicit: false };
}

function atPane(windowId: string, anchorRect: WorkspaceRect, point: WorkspacePoint, previous: WorkspaceDropIntent | null): WorkspaceDropIntent {
  const zone = paneZone(anchorRect, point);
  // The explicit Swap cell and terminal strips win immediately. Ordinary adjoining
  // regions keep an 8px exit margin.
  if (previous?.target.kind === "window" && previous.target.windowId === windowId
    && !zone.explicit
    && pointInRect(point, expand(previous.zoneRect, HYSTERESIS))) return previous;
  return { target: { kind: "window", windowId, edge: zone.edge }, anchorRect: { ...anchorRect }, zoneRect: zone.rect };
}

function outerIntent(point: WorkspacePoint, bounds: WorkspaceRect): WorkspaceDropIntent | null {
  const edges: Array<["left" | "right" | "top" | "bottom", number]> = [["left", point.x - bounds.x], ["right", bounds.x + bounds.width - point.x], ["top", point.y - bounds.y], ["bottom", bounds.y + bounds.height - point.y]];
  edges.sort((a, b) => Math.abs(a[1]) - Math.abs(b[1]));
  const chosen = edges.find(([, value]) => value < 0) ?? edges[0];
  if (chosen[1] >= 0 && chosen[1] > 8) return null;
  const edge = chosen[0], vertical = edge === "left" || edge === "right";
  const size = Math.min(8, vertical ? bounds.width : bounds.height);
  const zoneRect = vertical ? { ...bounds, x: edge === "right" ? bounds.x + bounds.width - size : bounds.x, width: size }
    : { ...bounds, y: edge === "bottom" ? bounds.y + bounds.height - size : bounds.y, height: size };
  return { target: { kind: "outer", edge }, anchorRect: { ...bounds }, zoneRect };
}

/**
 * The projection contains currently displayed pane rectangles, not a global pickup snapshot.
 * Only the engaged, visible guide anchor is sticky; leaving it acquires fresh displayed geometry.
 * The returned intent is shared by highlighting, candidate layout and release.
 */
export function resolveWorkspaceDropIntent(point: WorkspacePoint, projection: WorkspaceProjection, movingId: string, floating: Workspace["floating"], bounds: WorkspaceRect, previous: WorkspaceDropIntent | null = null, gutter = 8): WorkspaceDropIntent | null {
  if (floating[movingId] || !usable(bounds) || !pointInRect(point, expand(bounds, Math.max(0, gutter)))) return null;
  const outer = outerIntent(point, bounds);
  if (outer) return outer;
  const targets = [...projection.rects].filter(([id, rect]) => id !== movingId && !floating[id] && usable(rect));
  const previousTarget = previous?.target;
  if (previous && previousTarget?.kind === "window" && targets.some(([id]) => id === previousTarget.windowId)
    && pointInRect(point, expand(previous.anchorRect, HYSTERESIS))) {
    return atPane(previousTarget.windowId, previous.anchorRect, point, previous);
  }
  const nearby = targets.filter(([, rect]) => pointInRect(point, expand(rect, HYSTERESIS))).sort((a, b) => distance(point, a[1]) - distance(point, b[1]));
  return nearby[0] ? atPane(nearby[0][0], nearby[0][1], point, null) : null;
}
