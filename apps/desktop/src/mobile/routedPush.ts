// A routed push tap (#156): the native notice names the account by its local
// label only and carries no slot to the page, so the single inactive account
// the host reports as waiting is the one a tap can open. Anything ambiguous
// waits for the host to pass the tapped slot (see the U3 report).

import type { AccountSlotEntry } from "../bridge/accountsBridge";

/** The inactive account a routed wake belongs to, when the list holds exactly one. */
export function routedTapAccount(entries: readonly AccountSlotEntry[]): AccountSlotEntry | null {
  const waiting = entries.filter((entry) => !entry.active && entry.pushWaiting);
  return waiting.length === 1 ? waiting[0] ?? null : null;
}

/** The local label a routed notice may name; a display name is not a notice label. */
export function routedNoticeLabel(entry: AccountSlotEntry): string | null {
  return entry.label === "" ? null : entry.label;
}
