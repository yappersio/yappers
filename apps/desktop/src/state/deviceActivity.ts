// Local, bounded activity for the Devices map. Every signal comes from an existing app event or
// action: an invalidation scope, the sync status (the mailbox check time) or the local mark-read
// action. Nothing here opens a connection or reads a message.

import type { AppInvalidatedEvent } from "../bridge/stateEvents";

export type DeviceActivitySignal =
  | { kind: "dm_in"; peerAccountId: string }
  | { kind: "dm_out"; peerAccountId: string }
  | { kind: "space"; spaceId: string }
  | { kind: "mailbox" };

export interface DeviceActivitySource {
  /** The current mailbox check time; null before one completed. */
  mailboxCheckedAtMs: number | null;
}

/** Maps the existing invalidation scopes to the activity the map can show. */
export function activityForInvalidation(event: AppInvalidatedEvent): DeviceActivitySignal[] {
  const sent = new Set<string>();
  for (const scope of event.scopes) {
    if (scope.kind === "delivery") sent.add(scope.peerAccountId);
  }
  const seen = new Set<string>();
  const signals: DeviceActivitySignal[] = [];
  const push = (key: string, signal: DeviceActivitySignal) => {
    if (seen.has(key)) return;
    seen.add(key);
    signals.push(signal);
  };
  for (const scope of event.scopes) {
    if (scope.kind === "delivery") push(`out:${scope.peerAccountId}`, { kind: "dm_out", peerAccountId: scope.peerAccountId });
    else if (scope.kind === "conversation" && !sent.has(scope.peerAccountId)) {
      push(`in:${scope.peerAccountId}`, { kind: "dm_in", peerAccountId: scope.peerAccountId });
    } else if (scope.kind === "spaceChannel" || scope.kind === "spaceThread") {
      push(`space:${scope.spaceId}`, { kind: "space", spaceId: scope.spaceId });
    }
  }
  return signals;
}

/** A mailbox opportunity finished: the sync status's check time moved. */
export function mailboxActivity(previous: DeviceActivitySource, next: DeviceActivitySource): boolean {
  return next.mailboxCheckedAtMs !== null && next.mailboxCheckedAtMs !== previous.mailboxCheckedAtMs;
}

type ReadReceiptListener = (peerAccountId: string) => void;
const readReceiptListeners = new Set<ReadReceiptListener>();

/** The reader marked this conversation read; the confirmation is a local action, not a poll. */
export function reportReadReceipt(peerAccountId: string): void {
  for (const listener of [...readReceiptListeners]) listener(peerAccountId);
}

export function subscribeReadReceipts(listener: ReadReceiptListener): () => void {
  readReceiptListeners.add(listener);
  return () => readReceiptListeners.delete(listener);
}
