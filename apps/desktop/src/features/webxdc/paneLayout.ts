// Where the runner pane sits (note 33, S4): a column at the stage's end, under the stage header,
// with the route's content reflowing beside it, or, on a phone-sized window, a full-height sheet.
// The width the stage gives up is published here so toasts move beside the pane.

export const SHEET_BELOW_PX = 720;
const PANE_MIN_PX = 320;
const PANE_MAX_PX = 460;
const PANE_SHARE = 0.4;
/** What a resized docked pane always leaves the route's own content (the chat) beside it. */
const STAGE_KEEP_PX = 360;

export type PaneLayout =
  | { mode: "sheet" }
  | { mode: "docked"; width: number }
  | { mode: "focus"; chatWidth: number }
  | { mode: "full" };

/**
 * The pane's place for a stage `stageWidth` wide (null: no stage) in a window `viewportWidth`
 * wide, in the Yapp's layout (`webxdcLayout`): beside the chat a docked column, focused the stage
 * with the chat as a strip `chatWidth` wide at its end (0 when hidden), full screen the window.
 * A phone-sized window, or no stage, is always the full-height sheet. `dockedWidth` is the width
 * the person dragged the docked column to (`null`: never), kept within `dockedWidthBounds`.
 */
export function paneLayout(
  stageWidth: number | null,
  viewportWidth: number,
  layout: "chat" | "focus" | "full" = "chat",
  chatWidth = 0,
  dockedWidth: number | null = null,
): PaneLayout {
  if (stageWidth === null || viewportWidth < SHEET_BELOW_PX) return { mode: "sheet" };
  if (layout === "full") return { mode: "full" };
  if (layout === "focus") return { mode: "focus", chatWidth };
  if (dockedWidth !== null) return { mode: "docked", width: clampDockedWidth(dockedWidth, stageWidth) };
  return { mode: "docked", width: Math.round(Math.min(PANE_MAX_PX, Math.max(PANE_MIN_PX, stageWidth * PANE_SHARE))) };
}

/**
 * How narrow and how wide the person can drag the docked pane on a stage `stageWidth` wide: never
 * under the default's minimum, and always leaving the chat beside it room to read.
 */
export function dockedWidthBounds(stageWidth: number): { min: number; max: number } {
  return { min: PANE_MIN_PX, max: Math.max(PANE_MIN_PX, Math.round(stageWidth - STAGE_KEEP_PX)) };
}

export function clampDockedWidth(width: number, stageWidth: number): number {
  const { min, max } = dockedWidthBounds(stageWidth);
  return Math.round(Math.min(max, Math.max(min, width)));
}

// The docked width the person last dragged the pane to, for every Yapp, on this device and for
// this account (`scopedStorage`); a window too narrow for it clamps it, and keeps it.
const WIDTH_KEY = "hub.webxdc.paneWidth";

type WidthStore = Pick<Storage, "getItem" | "setItem" | "removeItem"> | null | undefined;

export function readDockedWidth(store: WidthStore): number | null {
  try {
    const held = Number(store?.getItem(WIDTH_KEY) ?? NaN);
    return Number.isFinite(held) && held > 0 ? Math.round(held) : null;
  } catch {
    return null;
  }
}

/** `null` forgets the dragged width: the pane goes back to its default share of the stage. */
export function writeDockedWidth(store: WidthStore, width: number | null): void {
  try {
    if (width === null) store?.removeItem(WIDTH_KEY);
    else store?.setItem(WIDTH_KEY, String(Math.round(width)));
  } catch {
    // A view preference: losing it only reopens the pane at its default width.
  }
}

/** The docked width one key press on the resize handle asks for (`null`: not a resize key). */
export function keyedDockedWidth(
  key: string,
  width: number,
  stageWidth: number,
  shift: boolean,
  rtl = false,
): number | null {
  const step = shift ? 64 : 16;
  const { min, max } = dockedWidthBounds(stageWidth);
  // The handle is the pane's start edge: moving it toward the start widens the pane.
  const start = rtl ? "ArrowRight" : "ArrowLeft";
  const end = start === "ArrowLeft" ? "ArrowRight" : "ArrowLeft";
  if (key === start) return clampDockedWidth(width + step, stageWidth);
  if (key === end) return clampDockedWidth(width - step, stageWidth);
  if (key === "Home") return min;
  if (key === "End") return max;
  return null;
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
