// A routed push tap (#156): the native notice carries the slot of the account it
// belongs to, so a tap switches to exactly that slot. An event without a slot
// falls back to the single inactive account the host reports as waiting.

import type { AccountSlotEntry } from "../bridge/accountsBridge";

/** The inactive account a routed wake belongs to: the tapped slot, else the only waiting one. */
export function routedTapAccount(
  entries: readonly AccountSlotEntry[],
  slot?: string,
): AccountSlotEntry | null {
  if (slot !== undefined) {
    return entries.find((entry) => entry.slot === slot && !entry.active) ?? null;
  }
  const waiting = entries.filter((entry) => !entry.active && entry.pushWaiting);
  return waiting.length === 1 ? waiting[0] ?? null : null;
}

/** The local label a routed notice may name; a display name is not a notice label. */
export function routedNoticeLabel(entry: AccountSlotEntry): string | null {
  return entry.label === "" ? null : entry.label;
}
