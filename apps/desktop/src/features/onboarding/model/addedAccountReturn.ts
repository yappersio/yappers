// The account an added empty slot was opened from (#156): the most recently
// used ready account on the device, else the newest other one. A first run
// lists only its own empty slot, so there is nowhere to go back to.

import type { AccountSlotEntry } from "../../../bridge/accountsBridge";

/** The account `Back to {label}` returns to, or null on a first run. */
export function addedAccountReturn(
  entries: readonly AccountSlotEntry[],
  currentSlot: string | null,
): AccountSlotEntry | null {
  const others = entries.filter((entry) => entry.slot !== currentSlot);
  if (others.length === 0) return null;
  const ready = others.filter((entry) => entry.state === "ready");
  const pool = ready.length > 0 ? ready : others;
  return [...pool].sort((left, right) =>
    (right.lastActiveAtMs ?? -1) - (left.lastActiveAtMs ?? -1))[0] ?? null;
}
