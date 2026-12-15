// Unreadable intents stay sealed for recovery. Only an explicit discard
// removes them. A failed discard offers another try for the remaining IDs.

import { createStore } from "zustand/vanilla";

import { discardPendingSend } from "../../bridge/pendingSendsBridge";
import { toast } from "../../shared/ui/overlay/toast";

export interface UnreadableSendsState {
  /** The ready account's kept rows that do not read, in the order they were written. */
  requestIds: readonly string[];
  /** A discard the reader asked for is on its way. */
  discarding: boolean;
}

export const unreadableSends = createStore<UnreadableSendsState>()(() => ({ requestIds: [], discarding: false }));

/** The launch reload of the ready account's kept rows found these unreadable (`durableSends.ts`). */
export function setUnreadableSends(requestIds: readonly string[]): void {
  unreadableSends.setState({ requestIds: [...requestIds], discarding: false });
}

/**
 * Discards the unreadable rows, as the reader asked. A row whose discard is acknowledged leaves the
 * list; one that fails stays, for another try. Resolves true when none is left.
 */
export async function discardUnreadableSends(
  discard: (requestId: string) => Promise<unknown> = discardPendingSend,
): Promise<boolean> {
  const { requestIds, discarding } = unreadableSends.getState();
  if (discarding) return false;
  if (requestIds.length === 0) return true;
  unreadableSends.setState({ discarding: true });
  const outcomes = await Promise.allSettled(requestIds.map((requestId) => discard(requestId)));
  const gone = new Set(requestIds.filter((_, index) => outcomes[index]?.status === "fulfilled"));
  const left = unreadableSends.getState().requestIds.filter((requestId) => !gone.has(requestId));
  unreadableSends.setState({ requestIds: left, discarding: false });
  return left.length === 0;
}

export interface UnreadableSendsCopy {
  title(count: number): string;
  description: string;
  discard: string;
  discarded: string;
  discardFailed: string;
}

const TOAST_KEY = "unreadable-pending-sends";

/** Offer recovery on detection and again if storage fills up. */
export function offerUnreadableSendsRecovery(errorCode: string, copy: UnreadableSendsCopy): void {
  if (errorCode !== "pending_sends_full" && errorCode !== "send_unreadable") return;
  const count = unreadableSends.getState().requestIds.length;
  if (count === 0) return;
  const offer = toast.show({
    tone: "warning",
    title: copy.title(count),
    description: copy.description,
    duration: "persistent",
    dedupeKey: TOAST_KEY,
    owner: "composer",
    action: {
      label: copy.discard,
      onAction: () => {
        toast.dismiss(offer);
        void discardUnreadableSends().then((done) => {
          toast.show({ tone: done ? "positive" : "danger", title: done ? copy.discarded : copy.discardFailed, owner: "composer" });
          if (!done) offerUnreadableSendsRecovery("send_unreadable", copy);
        });
      },
    },
  });
}
