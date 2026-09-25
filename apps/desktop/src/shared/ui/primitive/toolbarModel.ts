// HubToolbar's pure model (design-system 6.37): the APG toolbar's
// roving-tabindex focus movement. The message toolbar's own positioning
// (absolute, at the message's top-end corner, shown on hover/focus-within)
// is the view's job; this module only decides which item gets focus next.

export interface ToolbarItem {
  readonly id: string;
  readonly disabled?: boolean;
}

export type ToolbarOrientation = "horizontal" | "vertical";

const NEXT_KEY: Record<ToolbarOrientation, string> = { horizontal: "ArrowRight", vertical: "ArrowDown" };
const PREV_KEY: Record<ToolbarOrientation, string> = { horizontal: "ArrowLeft", vertical: "ArrowUp" };

function enabledIndexes(items: readonly ToolbarItem[]): number[] {
  return items.flatMap((item, index) => (item.disabled === true ? [] : [index]));
}

/**
 * The id that should receive focus after `key`, from `currentId`; `null`
 * when `key` is not a roving-focus key for this orientation, or no item is
 * enabled. Wraps at the ends (APG toolbar pattern); disabled items are
 * skipped, never focused.
 */
export function toolbarMoveFocus(
  items: readonly ToolbarItem[],
  currentId: string,
  key: string,
  orientation: ToolbarOrientation = "horizontal",
): string | null {
  const enabled = enabledIndexes(items);
  if (enabled.length === 0) return null;
  if (key === "Home") return items[enabled[0]].id;
  if (key === "End") return items[enabled[enabled.length - 1]].id;

  const step = key === NEXT_KEY[orientation] ? 1 : key === PREV_KEY[orientation] ? -1 : null;
  if (step === null) return null;

  const currentIndex = items.findIndex((item) => item.id === currentId);
  const positionInEnabled = enabled.indexOf(currentIndex);
  const from = positionInEnabled === -1 ? (step === 1 ? -1 : enabled.length) : positionInEnabled;
  const next = (from + step + enabled.length) % enabled.length;
  return items[enabled[next]].id;
}

/** The initial roving tab stop: the first enabled item, or `null` when every item is disabled. */
export function toolbarInitialFocus(items: readonly ToolbarItem[]): string | null {
  const enabled = enabledIndexes(items);
  return enabled.length === 0 ? null : items[enabled[0]].id;
}

/**
 * The roving tab stop to render: `requestedId` while it names an enabled
 * item, else the first enabled item (the requested one was removed or
 * disabled), else `null` when every item is disabled.
 */
export function toolbarRovingStop(items: readonly ToolbarItem[], requestedId: string): string | null {
  const requested = items.find((item) => item.id === requestedId);
  if (requested !== undefined && requested.disabled !== true) return requested.id;
  return toolbarInitialFocus(items);
}

/** The modifier state of a keydown (a React or DOM `KeyboardEvent` satisfies it). */
export interface KeyChordModifiers {
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
}

/**
 * Whether a keydown is an app shortcut chord that every roving-focus
 * primitive (toolbar, tabs, segmented control, accordion, slider, number
 * field) leaves alone: Alt, Ctrl and Meta combinations belong to the app's
 * shortcut registry (design-system 8.4: Alt+Up/Down is the next channel,
 * Ctrl+Alt+Up/Down the next Space), never to the focused control. Shift is
 * not a chord here: Shift+Arrow is the slider's own 10-step move.
 */
export function isAppShortcutChord(event: KeyChordModifiers): boolean {
  return event.altKey || event.ctrlKey || event.metaKey;
}
