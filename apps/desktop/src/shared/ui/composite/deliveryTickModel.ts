// Delivery tick vocabulary (design-system 6.48): one set of states for Spaces
// and direct messages, and the two mappings from what each backend reports.
// Honesty (design-system Appendix B): "delivered" appears only when the
// backend has evidence that a device of another person holds the message,
// Read requires an explicit authenticated read receipt.

import type { DeliveryTickState } from "../../theme/decorSlots";

export type { DeliveryTickState };

/**
 * The Spaces message DTO's `delivery` (ADR 0055 decision 57), mirrored here so
 * shared composites never import the bridge; P3's adapter passes it through.
 */
export type SpaceDelivery = "sent" | "delivered";

export const DELIVERY_TICK_STATES: readonly DeliveryTickState[] = [
  "sending",
  "queued",
  "sent",
  "delivered",
  "failed",
  "degraded",
];

/**
 * The direct-message delivery projection's kinds (`deliveryProjector.ts`):
 * `neutral` is a message with nothing to report (another person's message).
 */
export type DirectDeliveryKind = "neutral" | "pending" | "queued" | "verified" | "read" | "failed" | "degraded";

/**
 * Spaces: the message DTO's `delivery` (ADR 0055 decision 57). `null` is a
 * message another account wrote, which shows no tick; `sent` is committed on
 * this device; `delivered` is held by a device of another account.
 */
export function spaceDeliveryTick(delivery: SpaceDelivery | null): DeliveryTickState | null {
  switch (delivery) {
    case null:
      return null;
    case "sent":
      return "sent";
    case "delivered":
      return "delivered";
  }
}

/** Direct messages: the existing delivery projection. `verified` is the only evidence of delivery. */
export function directDeliveryTick(kind: DirectDeliveryKind): DeliveryTickState | null {
  switch (kind) {
    case "neutral":
      return null;
    case "pending":
      return "sending";
    case "queued":
      return "sent";
    case "verified":
    case "read":
      return "delivered";
    case "failed":
      return "failed";
    case "degraded":
      return "degraded";
  }
}

/** The glyph carries a secondary dot: queued (held for a peer) and degraded. */
export function tickHasDot(state: DeliveryTickState): boolean {
  return state === "queued" || state === "degraded";
}

/**
 * Whether the row offers Retry (toolbar and context menu). Design-system 6.48
 * ties Retry to `failed`; direct messages pass the delivery projection's own
 * `retryEligible`, which is the authority there (a failed direct message is
 * never retryable, a pending, queued or degraded one may be). Spaces never
 * show `failed`.
 */
export function tickOffersRetry(state: DeliveryTickState, retryEligible?: boolean): boolean {
  return retryEligible ?? state === "failed";
}
