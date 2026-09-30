// A file dragged over the window, from a composer's point of view (test round 1, B4): whether it is
// over the conversation this composer belongs to, and what to do when it is let go there. Pure.

import type { DropPosition, FileDropEvent } from "../../bridge/fileDropBridge";

export interface DropState {
  /** A file is being dragged over the conversation. */
  over: boolean;
  /** How many files are being dragged (what the operating system said when they entered). */
  count: number;
}

export const NO_DROP: DropState = { over: false, count: 0 };

/**
 * What one drag event does. `inside` says whether the pointer is over the conversation (the caller
 * asks the page what is under it). Letting go inside hands the paths over, and every drop, leave
 * and cancelled drag ends the highlight.
 */
export function nextDropState(
  state: DropState,
  event: FileDropEvent,
  inside: boolean,
): { state: DropState; dropped: string[] | null } {
  switch (event.type) {
    case "enter":
      return { state: { over: inside, count: event.paths.length }, dropped: null };
    case "over":
      return { state: state.over === inside ? state : { ...state, over: inside }, dropped: null };
    case "drop":
      return { state: NO_DROP, dropped: inside && event.paths.length > 0 ? event.paths : null };
    case "leave":
      return { state: NO_DROP, dropped: null };
  }
}

/** A position in physical pixels of the window as a point of the page (CSS pixels). */
export function pagePoint(position: DropPosition, scale: number): DropPosition {
  const factor = Number.isFinite(scale) && scale > 0 ? scale : 1;
  return { x: position.x / factor, y: position.y / factor };
}
