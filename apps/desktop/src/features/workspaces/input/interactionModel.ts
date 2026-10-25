import type { Workspace, WorkspaceDockEdge, WorkspaceProjection, WorkspaceRect } from "../model/types";
import { dockWindow, insertWindow, projectWorkspace, setFloatingRect, swapWindows } from "../model/tree";

export interface WorkspacePoint { x: number; y: number }
export type DropEdge = "left" | "right" | "top" | "bottom" | "center";
export type WorkspaceDropTarget = { kind: "window"; windowId: string; edge: DropEdge } | { kind: "outer"; edge: WorkspaceDockEdge };

export function pointInRect(point: WorkspacePoint, rect: WorkspaceRect): boolean {
  return point.x >= rect.x && point.y >= rect.y && point.x <= rect.x + rect.width && point.y <= rect.y + rect.height;
}

export function clampedFloatingRect(rect: WorkspaceRect, bounds: WorkspaceRect): WorkspaceRect {
  const width = Math.max(1, Math.min(rect.width, bounds.width));
  const height = Math.max(1, Math.min(rect.height, bounds.height));
  return { width, height,
    x: Math.max(bounds.x, Math.min(rect.x, bounds.x + bounds.width - width)),
    y: Math.max(bounds.y, Math.min(rect.y, bounds.y + bounds.height - height)) };
}

export function liftedWindowRect(original: WorkspaceRect, pointer: WorkspacePoint, start: WorkspacePoint, bounds: WorkspaceRect): WorkspaceRect {
  const width = Math.min(original.width, 440, bounds.width);
  const height = Math.min(original.height, 360, bounds.height);
  const offsetX = Math.max(16, Math.min(width - 16, (start.x - original.x) / original.width * width));
  const offsetY = Math.max(5, Math.min(32, start.y - original.y));
  // A transient lift may overhang the stage so its grip never detaches from the pointer.
  return { x: pointer.x - offsetX, y: pointer.y - offsetY, width, height };
}

/** Real neighbors occupy their candidate slots; the one lifted window stays with the pointer. */
export function gestureProjection(proposal: Workspace, bounds: WorkspaceRect, gap: number, moving?: { id: string; rect: WorkspaceRect }): WorkspaceProjection {
  const projection = projectWorkspace(proposal, bounds, gap);
  if (!moving || !proposal.windows[moving.id]) return projection;
  const rects = new Map(projection.rects);
  rects.set(moving.id, moving.rect);
  return { ...projection, rects, visible: [...rects.keys()], parked: projection.parked.filter(id => id !== moving.id) };
}

/** Commit and preview call the same operation. The original tree supplies center-swap slots. */
export function droppedWorkspace(workspace: Workspace, id: string, target: WorkspaceDropTarget | null, floatingRect: WorkspaceRect, bounds: WorkspaceRect, gap = 8): Workspace {
  if (!workspace.windows[id]) return workspace;
  if (workspace.floating[id]) return setFloatingRect(workspace, id, floatingRect, bounds);
  if (!target) return workspace;
  if (target.kind === "outer") return dockWindow(workspace, id, target.edge, bounds, gap);
  if (!workspace.windows[target.windowId] || target.windowId === id) return workspace;
  if (target.edge === "center") return { ...swapWindows(workspace, id, target.windowId), focusedId: id, promoted: undefined };
  return insertWindow(workspace, workspace.windows[id], { anchorId: target.windowId, direction: target.edge, bounds, gap });
}

/** Directional focus uses geometry, so it works for tiles and free windows alike. */
export function neighboringWindow(projection: WorkspaceProjection, focusedId: string | null, direction: "left" | "right" | "up" | "down"): string | null {
  const from = focusedId ? projection.rects.get(focusedId) : null;
  if (!from) return projection.visible[0] ?? null;
  const horizontal = direction === "left" || direction === "right";
  const sign = direction === "left" || direction === "up" ? -1 : 1;
  let best: { id: string; score: number } | null = null;
  for (const [id, rect] of projection.rects) {
    if (id === focusedId) continue;
    const dx = rect.x + rect.width / 2 - from.x - from.width / 2;
    const dy = rect.y + rect.height / 2 - from.y - from.height / 2;
    const forward = (horizontal ? dx : dy) * sign;
    if (forward <= 1) continue;
    const score = forward + Math.abs(horizontal ? dy : dx) * 2;
    if (!best || score < best.score) best = { id, score };
  }
  return best?.id ?? null;
}

export function isWorkspaceEditingTarget(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest("input,textarea,select,[contenteditable=true],[role=dialog],[role=menu]"));
}
