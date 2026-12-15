// Kept sends this version cannot read (FE-02, G0 finding 4): a row the native store opened for this
// device but whose intent `decodeSendIntent` refuses -- written by a later version, or damaged. Such
// a row is never sent, shown as a message or dropped on its own: a compatible version may still read
// it. It does take one of the device's waiting-message slots (`hub_store`'s pending-send quota), so
// when a send is refused because they are full and some of them are rows like this, the reader is
// told so and offered to discard them; that frees the space, and the refused draft -- given back to
// the composer whole -- can be sent again.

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

/**
 * After a send was refused with `errorCode`: when the waiting messages are full and some of them
 * cannot be read here, says so and offers to discard those (a toast that stays until answered).
 */
export function offerUnreadableSendsRecovery(errorCode: string, copy: UnreadableSendsCopy): void {
  if (errorCode !== "pending_sends_full") return;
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
        });
      },
    },
  });
}
