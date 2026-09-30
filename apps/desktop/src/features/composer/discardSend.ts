// Discarding a message that failed to send (test round 1, the last UI step; owner 2026-09-29:
// every action that loses data asks first). A failed row is the only copy of what the person
// wrote -- the composer cleared when the send queue took it -- so its Discard asks through the
// shared confirm before the queue drops it, in the Space channels and in the direct messages
// alike. The question closes on its own when the row is no longer a failed one (sent again from
// another click, or already discarded), and the row is read again once the person says yes.

import type { MessageCatalog } from "../../i18n/types";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import type { SendQueue } from "../../state/sendQueue";

/** Whether the queue still holds `localId` as a failed row, the only kind Discard is offered on. */
export function isFailedSend<Target>(
  queue: Pick<SendQueue<Target>, "store">,
  localId: string,
): boolean {
  return queue.store.getState().status[localId]?.state === "failed";
}

/**
 * Asks whether to discard the failed message `localId`, and drops it from `queue` once the person
 * says yes (`true`). Nothing is dropped on Cancel, on Escape or when the row changed meanwhile.
 */
export async function askDiscardSend<Target>(
  confirm: Confirm,
  queue: Pick<SendQueue<Target>, "store" | "discard">,
  localId: string,
  text: MessageCatalog["composer"],
): Promise<boolean> {
  const answer = await confirm({
    title: text.discardSendTitle,
    description: text.discardSendDetail,
    confirmLabel: text.discardSendConfirm,
    tone: "danger",
    target: {
      key: `discard-send:${localId}`,
      isCurrent: () => isFailedSend(queue, localId),
      invalidatedMessage: text.discardSendChanged,
    },
  });
  if (answer.status !== "confirmed") return false;
  // The row is read again now that the person said yes: it may have been sent again meanwhile.
  if (!isFailedSend(queue, localId)) return false;
  queue.discard(localId);
  return true;
}
