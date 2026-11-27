// The one phone press waiting to become a long press, whichever row owns it. Rows arm it and
// cancel it; one scroll listener and one swipe listener on the page cancel only that press, not
// one closure per mounted row.

interface PendingPress {
  owner: object;
  x: number;
  y: number;
  timer: ReturnType<typeof setTimeout>;
  cleanup(): void;
}

let pending: PendingPress | null = null;
let listenerUsers = 0;

function cancelFromPage(): void {
  cancelPendingPress();
}

/** Cancels the pending press, or only the one `owner` armed. */
export function cancelPendingPress(owner?: object): void {
  const press = pending;
  if (press === null || (owner !== undefined && press.owner !== owner)) return;
  pending = null;
  clearTimeout(press.timer);
  press.cleanup();
}

/** Who armed the pending press, if any. */
export function pendingPressOwner(): object | null {
  return pending?.owner ?? null;
}

/** Where the pending press started, when `owner` armed it. */
export function pendingPressPoint(owner: object): { x: number; y: number } | null {
  return pending?.owner === owner ? { x: pending.x, y: pending.y } : null;
}

/** Makes `timer` the one pending press, replacing any earlier one. */
export function armPendingPress(
  owner: object,
  point: { x: number; y: number },
  timer: ReturnType<typeof setTimeout>,
  cleanup: () => void,
): void {
  cancelPendingPress();
  pending = { owner, x: point.x, y: point.y, timer, cleanup };
}

/** One scroll and one swipe listener for the page, added with the first press-capable row. */
export function holdPageCancelListeners(): void {
  listenerUsers += 1;
  if (listenerUsers > 1) return;
  window.addEventListener("hub:mobile-swipe-start", cancelFromPage);
  window.addEventListener("scroll", cancelFromPage, true);
}

export function releasePageCancelListeners(): void {
  if (listenerUsers === 0) return;
  listenerUsers -= 1;
  if (listenerUsers > 0) return;
  window.removeEventListener("hub:mobile-swipe-start", cancelFromPage);
  window.removeEventListener("scroll", cancelFromPage, true);
  cancelPendingPress();
}
