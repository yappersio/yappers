// Discarding a message that failed to send (test round 1, the last UI step; decision 2026-09-29:
// every action that loses data asks first). A failed row is the only copy of what the person
// wrote -- the composer cleared when the send queue took it -- so its Discard asks through the
// shared confirm before the queue drops it, in the Space channels and in the direct messages
// alike. The question closes on its own when the row is no longer a failed one (sent again from
// another click, or already discarded), and the row is read again once the person says yes.

import type { MessageCatalog } from "../../i18n/types";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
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
    action: async () => {
      if (!isFailedSend(queue, localId)) return { ok: false, message: text.discardSendChanged };
      try {
        const discarded = await queue.discard(localId);
        return discarded ? { ok: true, value: true } : { ok: false, message: text.discardSendChanged };
      } catch {
        if (!isFailedSend(queue, localId)) return { ok: false, message: text.discardSendChanged };
        toast.show({ tone: "danger", title: text.discardSendFailed, dedupeKey: `discard-send:${localId}` });
        return { ok: false, message: text.discardSendFailed };
      }
    },
    target: {
      key: `discard-send:${localId}`,
      isCurrent: () => isFailedSend(queue, localId),
      invalidatedMessage: text.discardSendChanged,
    },
  });
  return answer.status === "confirmed" && answer.value === true;
}
