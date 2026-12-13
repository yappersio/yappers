/**
 * The Canvas call panel's visibility, per open Canvas. It is deliberately outside the workspace
 * document: a call is not part of a saved layout, so closing the panel hides it without deleting
 * the call or touching the arrangement. The panel opens when a call becomes active and the
 * reader can reopen it from the call strip, the nav footer's voice panel or a chat header.
 */
import { useSyncExternalStore } from "react";
import { WORKSPACE_MIN_HEIGHT, WORKSPACE_MIN_WIDTH, type WorkspaceRect } from "../model/types";

/** Reserve a column or row before projecting rooms. Only tiny canvases require overlap. */
export function callLayout(stage: WorkspaceRect, gap: number, shown: boolean) {
  if (shown && stage.width >= 2 * WORKSPACE_MIN_WIDTH + gap) {
    const width = Math.max(WORKSPACE_MIN_WIDTH, Math.min(520, Math.round(stage.width * .38)));
    const rooms = { ...stage, width: stage.width - width - gap };
    return { rooms, call: { ...stage, x: stage.x + rooms.width + gap, width } };
  }
  if (shown && stage.height >= 2 * WORKSPACE_MIN_HEIGHT + gap) {
    const height = Math.max(WORKSPACE_MIN_HEIGHT, Math.min(420, Math.round(stage.height * .38)));
    const rooms = { ...stage, height: stage.height - height - gap };
    return { rooms, call: { ...stage, y: stage.y + rooms.height + gap, height } };
  }
  return { rooms: stage, call: null };
}

export interface CanvasCallPanelState {
  /** A desktop Canvas is mounted and owns the panel. */
  active: boolean;
  /** The reader closed the panel; the call and its mounted media continue. */
  hidden: boolean;
}

let state: CanvasCallPanelState = { active: false, hidden: false };
const listeners = new Set<() => void>();

function publish(next: CanvasCallPanelState): void {
  if (next.active === state.active && next.hidden === state.hidden) return;
  state = next;
  for (const listener of [...listeners]) listener();
}

/** Called by the Canvas route on mount and unmount. */
export function setCanvasCallPanelActive(active: boolean): void {
  publish({ active, hidden: active ? state.hidden : false });
}

/** Closing the panel: the picture goes, the call stays. */
export function hideCanvasCallPanel(): void {
  if (!state.active || state.hidden) return;
  publish({ ...state, hidden: true });
}

/** Reopening from the strip, the nav footer or a chat header; false outside a Canvas. */
export function showCanvasCallPanel(): boolean {
  if (!state.active) return false;
  if (state.hidden) publish({ ...state, hidden: false });
  return true;
}

/** The current state without subscribing (the panel and the tests read it once). */
export function canvasCallPanelSnapshot(): CanvasCallPanelState {
  return state;
}

export function useCanvasCallPanel(): CanvasCallPanelState {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    canvasCallPanelSnapshot,
    canvasCallPanelSnapshot,
  );
}
