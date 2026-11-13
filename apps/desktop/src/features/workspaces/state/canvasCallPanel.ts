/**
 * The Canvas call panel's visibility, per open Canvas. It is deliberately outside the workspace
 * document: a call is not part of a saved layout, so closing the panel hides it without deleting
 * the call or touching the arrangement. The panel opens when a call becomes active and the
 * reader can reopen it from the call strip, the nav footer's voice panel or a chat header.
 */
import { useSyncExternalStore } from "react";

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
