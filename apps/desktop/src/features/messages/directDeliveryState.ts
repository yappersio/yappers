// What an own direct message's tick says (DM-7), one label per state the message is really in
// (docs/design/protocol-guarantees.md, 1.2): still in this device's send queue, handed over,
// refused; then, once the backend accepted it, queued on this device, held by the peer's
// mailbox, delivered by a receipt, or stopped. The glyph stays the shared vocabulary's
// (`deliveryTickModel.ts`); only the label tells the queue apart from the mailbox.

import {
  directDeliveryTick,
  type DeliveryTickState,
  type DirectDeliveryKind,
} from "../../shared/ui/composite/deliveryTickModel";
import type { SendItemState } from "../../state/sendQueue";

export type DirectDeliveryLabel =
  /** In this device's send queue, not handed to the backend yet. */
  | "waiting"
  /** Being handed to the backend. */
  | "sending"
  /** The backend refused it: Retry or Discard. */
  | "notSent"
  /** Accepted and saved on this device; no receipt and no mailbox copy yet. */
  | "queuedHere"
  /** A mailbox of the peer accepted a copy; no receipt yet. */
  | "inMailbox"
  /** Sent, and this device holds no receipt state for it (another device sent it). */
  | "sent"
  /** A device of the peer confirmed it with a receipt. */
  | "delivered"
  /** Delivery stopped (cancelled). */
  | "notDelivered"
  /** The delivery state could not be read. */
  | "unknown";

export interface DirectTick {
  state: DeliveryTickState;
  label: DirectDeliveryLabel;
}

/** A queued intent is distinct from an accepted DM; text intents may already be sealed natively. */
export function pendingDirectTick(state: SendItemState): DirectTick {
  switch (state) {
    case "queued":
      return { state: "queued", label: "waiting" };
    case "sending":
    case "sent":
      return { state: "sending", label: "sending" };
    case "failed":
      return { state: "failed", label: "notSent" };
  }
}

const PROJECTED_LABELS: Record<Exclude<DirectDeliveryKind, "neutral">, DirectDeliveryLabel> = {
  pending: "queuedHere",
  queued: "inMailbox",
  verified: "delivered",
  failed: "notDelivered",
  degraded: "unknown",
};

/** An accepted message's tick from its delivery projection; none for `neutral`. */
export function projectedDirectTick(kind: DirectDeliveryKind | "sent"): DirectTick | null {
  if (kind === "sent") return { state: "sent", label: "sent" };
  const state = directDeliveryTick(kind);
  if (state === null || kind === "neutral") return null;
  return { state, label: PROJECTED_LABELS[kind] };
}
