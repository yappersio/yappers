// What the DM history sync status says to a conversation (`bridge/dmHistorySyncBridge.ts`): a
// new device pulls the DM history of the account's other devices, and says so only while it has
// pulled part of it. Pure functions over the status; the store that holds it is
// `dmHistorySyncStore.ts`.
//
// A peer is behind while its `cursor` is short of its `head`: the log reaches further than this
// device has pulled. Only that is shown. The brief runs a new message sets off (`syncing` with
// the cursor at the head) are not history to wait for, and a peer that has not answered yet has
// no head to be short of. A peer whose last attempt failed (`error`) is not worked on right now
// -- the backend retries it with a growing delay -- so it is not "syncing" either; a code like
// `peer_unavailable` or `peer_needs_update` is nothing the reader can act on. The progress is the
// pulled share of what the working peers' logs hold.

import type { DmHistorySyncStatus } from "../../bridge/dmHistorySyncBridge";

/** How long a sync must hold before it is shown, so a brief catch-up never flashes a notice. */
export const DM_HISTORY_SYNC_SHOW_DELAY_MS = 1_200;

/** History still being pulled, and how far along (a whole percent below 100). */
export interface DmHistorySyncView {
  percent: number;
}

/** The sync `status` shows for `accountId`, or `null` when no history is being pulled. */
export function dmHistorySyncView(
  status: DmHistorySyncStatus | null,
  accountId: string,
): DmHistorySyncView | null {
  if (status === null || !status.running || status.accountId !== accountId) return null;
  let pulled = 0n;
  let total = 0n;
  for (const peer of status.peers) {
    if (peer.error !== null) continue;
    const cursor = BigInt(peer.cursor);
    const head = BigInt(peer.head);
    if (cursor >= head) continue;
    pulled += cursor;
    total += head;
  }
  if (total === 0n) return null;
  return { percent: Number((pulled * 100n) / total) };
}
