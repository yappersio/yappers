// Why a Space file waits for a holder, and whether Retry can change it now. The backend reports a
// waiting file's verified bytes and whether a retry runs, not why its last try failed; the card
// judges the two causes this device can see itself: it has no network, or the sender (the file's
// uploader) is not online in the Space. Anything else is "no holder reached yet". The backend
// already tries again on its own (backoff, and at once when a holder comes online), so Retry is
// offered only where it can do something: when the sender is, or may be, reachable.

import { useSyncExternalStore } from "react";

import { useSpacePresence } from "../../app/shell/spacePresence";
import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";

export type AttachmentWaitCause = "network" | "sender" | "holders";

export interface AttachmentWaitFacts {
  cause: AttachmentWaitCause;
  /** Retry would do something now; false while the cause is one only time or a return cures. */
  retryHelps: boolean;
}

/** The cause from what this device can see (pure). `senderOnline` is null while it is not known. */
export function attachmentWaitCause(networkOnline: boolean, senderOnline: boolean | null): AttachmentWaitFacts {
  if (!networkOnline) return { cause: "network", retryHelps: false };
  if (senderOnline === false) return { cause: "sender", retryHelps: false };
  return { cause: "holders", retryHelps: true };
}

/** Whether `senderAccountId` is online in `presence`; null when either is unknown. */
export function senderOnline(presence: ScopedSpacePresence | null, senderAccountId: string | undefined): boolean | null {
  if (presence === null || senderAccountId === undefined) return null;
  const member = presence.members.find((candidate) => candidate.accountId === senderAccountId);
  return member === undefined ? null : member.online;
}

function subscribeNetwork(onChange: () => void): () => void {
  window.addEventListener("online", onChange);
  window.addEventListener("offline", onChange);
  return () => {
    window.removeEventListener("online", onChange);
    window.removeEventListener("offline", onChange);
  };
}

function networkNow(): boolean {
  return typeof navigator === "undefined" || navigator.onLine !== false;
}

/** The waiting file's cause, live; reads presence only while `enabled` (the file is waiting). */
export function useAttachmentWaitCause(
  accountId: string,
  spaceId: string,
  senderAccountId: string | undefined,
  enabled: boolean,
): AttachmentWaitFacts {
  const online = useSyncExternalStore(subscribeNetwork, networkNow, () => true);
  const presence = useSpacePresence(accountId, enabled ? spaceId : null);
  return attachmentWaitCause(online, senderOnline(presence, senderAccountId));
}
