import { useCallback, useEffect, useRef, useState } from "react";

import {
  cancelDelivery,
  commandErrorCode,
  retryDelivery,
  type ConversationMessageSnapshot,
  type DeliveryActionResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDeliveryTick } from "../../shared/ui/composite/HubDeliveryTick";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import type { DirectTick } from "./directDeliveryState";

/**
 * An own direct message's delivery tick (design-system 6.48): the active
 * experience's glyph for `tick.state`, named and described from the catalog
 * by `tick.label`, the state the message is really in (DM-7). "Delivered"
 * means a verified receipt from a device of the other person, never that
 * they read it.
 */
export function DeliveryIndicator({ tick }: { tick: DirectTick }) {
  const { messages } = useI18n();
  const text = messages.messages;
  return (
    <HubDeliveryTick
      state={tick.state}
      label={text.deliveryTickLabel(tick.label)}
      description={text.deliveryTickDescription(tick.label)}
    />
  );
}

/** What a finished Cancel request did, as the backend reports it. */
export type CancelOutcome =
  /** Local retries stopped and no mailbox copy is left behind. */
  | "cancelled"
  /** Local retries stopped, but the mailbox copy could not be withdrawn. */
  | "cancelled-mailbox-kept"
  /** Nothing was cancelled (the delivery had already finished). */
  | "nothing";

export function cancelOutcome(response: DeliveryActionResponse): CancelOutcome {
  if (response.state !== "cancelled") return "nothing";
  return response.mailboxDelete === "failed" ? "cancelled-mailbox-kept" : "cancelled";
}

export interface DeliveryActions {
  /** Asks the backend to try again now; the outcome arrives through the projection. */
  retry(): void;
  /** Asks first, then stops local retries and withdraws a mailbox copy. */
  cancel(): void;
  busy: boolean;
}

/**
 * Retry and Cancel of one own message's delivery (the existing actions the
 * Activity screen also runs), for a row whose delivery can still be acted
 * on. A late answer for an older request never changes this row's state,
 * but its outcome is still reported: failures and partial cancels are
 * toasts even when the row has gone. The confirmation closes by itself when
 * the delivery stops being actionable while it is open: `isActionable`
 * reads the live projection, not the value this row rendered with.
 */
export function useDeliveryActions(
  message: ConversationMessageSnapshot,
  peerName: string,
  isActionable: () => boolean,
  onChanged: () => void,
): DeliveryActions {
  const { messages } = useI18n();
  const text = messages.messages;
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const target = `${message.peerAccountId}:${message.deliveryId}`;

  useEffect(() => {
    generation.current += 1;
    setBusy(false);
    return () => {
      generation.current += 1;
    };
  }, [target]);

  const run = useCallback(
    async (action: "retry" | "cancel") => {
      generation.current += 1;
      const requestGeneration = generation.current;
      setBusy(true);
      try {
        if (action === "retry") {
          await retryDelivery(message.peerAccountId, message.deliveryId);
          announceMessage(text.retryRequested);
        } else {
          const outcome = cancelOutcome(
            await cancelDelivery(message.peerAccountId, message.deliveryId),
          );
          if (outcome === "cancelled") {
            announceMessage(text.cancelRequested);
          } else {
            const nothing = outcome === "nothing";
            toast.show({
              tone: nothing ? "info" : "warning",
              title: nothing ? text.cancelNothingTitle : text.cancelMailboxKeptTitle,
              description: nothing ? text.cancelNothingDetail : text.cancelMailboxKeptDetail,
              dedupeKey: `dm-delivery:${message.deliveryId}`,
            });
          }
        }
        onChanged();
      } catch (error) {
        toast.show({
          tone: "danger",
          title: action === "retry" ? text.retryFailedTitle : text.cancelFailedTitle,
          description: text.controlFailed(commandErrorCode(error)),
          dedupeKey: `dm-delivery:${message.deliveryId}`,
        });
      } finally {
        if (generation.current === requestGeneration) setBusy(false);
      }
    },
    [message.deliveryId, message.peerAccountId, onChanged, text],
  );

  const retry = useCallback(() => {
    if (!busy) void run("retry");
  }, [busy, run]);

  const cancel = useCallback(() => {
    if (busy) return;
    void confirm({
      title: text.cancelDeliveryTitle,
      description: text.cancelDeliveryDetail(peerName),
      confirmLabel: text.cancelDelivery,
      cancelLabel: text.keepDelivery,
      tone: "danger",
      target: {
        key: `dm-delivery:${message.deliveryId}`,
        isCurrent: isActionable,
        invalidatedMessage: text.cancelNoLongerNeeded,
      },
    }).then((answer) => {
      if (answer.status !== "confirmed") return;
      // Delivered while the question was open: there is nothing left to cancel.
      if (!isActionable()) {
        toast.show({ tone: "info", title: text.cancelNoLongerNeeded });
        return;
      }
      void run("cancel");
    });
  }, [busy, confirm, isActionable, message.deliveryId, peerName, run, text]);

  return { retry, cancel, busy };
}
