// Where the runner pane sits (note 33, S4): a column at the stage's end, under the stage header,
// with the route's content reflowing beside it, or, on a phone-sized window, a full-height sheet.
// The width the stage gives up is published here so toasts move beside the pane.

export const SHEET_BELOW_PX = 720;
const PANE_MIN_PX = 320;
const PANE_MAX_PX = 460;
const PANE_SHARE = 0.4;

export type PaneLayout = { mode: "sheet" } | { mode: "docked"; width: number };

/** The pane's place for a stage `stageWidth` wide (null: no stage) in a window `viewportWidth` wide. */
export function paneLayout(stageWidth: number | null, viewportWidth: number): PaneLayout {
  if (stageWidth === null || viewportWidth < SHEET_BELOW_PX) return { mode: "sheet" };
  return { mode: "docked", width: Math.round(Math.min(PANE_MAX_PX, Math.max(PANE_MIN_PX, stageWidth * PANE_SHARE))) };
}

// The inset the stage's end edge gives up while the pane is docked: the toast deck reads it so a
// toast never lands on the app.
let inset = 0;
const listeners = new Set<() => void>();

export function webxdcPaneInset(): number {
  return inset;
}

export function setWebxdcPaneInset(next: number): void {
  if (next === inset) return;
  inset = next;
  for (const listener of [...listeners]) listener();
}

export function subscribeWebxdcPaneInset(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
