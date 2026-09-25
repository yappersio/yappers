// HubTabs' pure model (design-system 6.23): roving-tabindex focus movement
// and the neighbor a closed tab hands focus to. Activation timing (automatic,
// or manual with Enter/Space triggering a backend query) and mounting panels
// in `<Activity mode="hidden">` are the view's job; this module only decides
// which id gets focus next.

export interface TabItem {
  readonly id: string;
  readonly disabled?: boolean;
}

export type TabsOrientation = "horizontal" | "vertical";

const NEXT_KEY: Record<TabsOrientation, string> = { horizontal: "ArrowRight", vertical: "ArrowDown" };
const PREV_KEY: Record<TabsOrientation, string> = { horizontal: "ArrowLeft", vertical: "ArrowUp" };

function enabledIndexes(items: readonly TabItem[]): number[] {
  return items.flatMap((item, index) => (item.disabled === true ? [] : [index]));
}

/**
 * The id that should receive focus after `key`, from `currentId`; `null`
 * when `key` is not a roving-focus key for this orientation, or no tab is
 * enabled. Wraps at the ends (APG tabs pattern); disabled tabs are skipped,
 * never focused. `currentId` need not be enabled or even present (Left/Right
 * still resolve to the first/last enabled tab in that case).
 */
export function tabsMoveFocus(
  items: readonly TabItem[],
  currentId: string,
  key: string,
  orientation: TabsOrientation = "horizontal",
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

/**
 * Focus's destination after closing `closedId` (Delete on a closable tab,
 * design-system 6.23): the next enabled tab, else the previous, else `null`
 * when none remain.
 */
export function tabsNeighborAfterClose(items: readonly TabItem[], closedId: string): string | null {
  const index = items.findIndex((item) => item.id === closedId);
  if (index === -1) return null;
  for (let i = index + 1; i < items.length; i++) {
    if (items[i].disabled !== true) return items[i].id;
  }
  for (let i = index - 1; i >= 0; i--) {
    if (items[i].disabled !== true) return items[i].id;
  }
  return null;
}
