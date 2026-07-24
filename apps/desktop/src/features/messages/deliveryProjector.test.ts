import { describe, expect, it } from "vitest";

import type {
  ActivityItemSnapshot,
  ConversationMessageSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { projectMessageDelivery } from "./deliveryProjector";

const message: ConversationMessageSnapshot = {
  direction: "outgoing",
  peerAccountId: "peer",
  deliveryId: "delivery",
  packetId: "packet",
  createdAtMs: 1,
  admittedAtMs: 2,
  archiveSeq: "3",
  text: "secret body excluded from projection",
};

describe("message delivery projector", () => {
  it("stays neutral without a stable projection", () => {
    expect(projectMessageDelivery(message, undefined, [])).toEqual({
      kind: "neutral",
      retryEligible: false,
    });
    expect(
      projectMessageDelivery(message, undefined, [
        activity({
          deliveryId: "other",
          packetId: "other-packet",
          state: "received",
        }),
      ]),
    ).toEqual({ kind: "neutral", retryEligible: false });
  });

  it("uses verified response or matching verified Activity only", () => {
    expect(
      projectMessageDelivery(
        message,
        response({ receiptVerified: true }),
        [],
      ),
    ).toEqual({ kind: "verified", retryEligible: false });
    expect(
      projectMessageDelivery(message, undefined, [
        activity({ state: "received" }),
      ]),
    ).toEqual({ kind: "verified", retryEligible: false });
  });

  it("keeps mailbox submission queued and outbox work pending", () => {
    expect(
      projectMessageDelivery(
        message,
        response({
          deliveryPath: "mailbox_submitted",
          outboxPending: true,
        }),
        [],
      ),
    ).toEqual({ kind: "queued", retryEligible: false });
    expect(
      projectMessageDelivery(
        message,
        response({ deliveryPath: "deferred", outboxPending: true }),
        [],
      ),
    ).toEqual({ kind: "pending", retryEligible: false });
    expect(
      projectMessageDelivery(
        message,
        response({
          deliveryPath: "direct_receipt",
          receiptVerified: false,
          outboxPending: false,
        }),
        [],
      ),
    ).toEqual({ kind: "degraded", retryEligible: false });
  });

  it("allows retry only from matching backend Activity state", () => {
    expect(
      projectMessageDelivery(message, undefined, [
        activity({ state: "pending" }),
      ]),
    ).toEqual({ kind: "pending", retryEligible: true });
    expect(
      projectMessageDelivery(
        message,
        response({ deliveryStateDegraded: true }),
        [activity({ state: "retrying" })],
      ),
    ).toEqual({ kind: "degraded", retryEligible: true });
    expect(
      projectMessageDelivery(message, undefined, [
        activity({ state: "failed" }),
      ]),
    ).toEqual({ kind: "failed", retryEligible: false });
  });

  it("never carries message text into the delivery projection", () => {
    expect(JSON.stringify(projectMessageDelivery(message, undefined, []))).not
      .toContain(message.text);
  });
});

function response(
  overrides: Partial<PacketDeliveryResponse>,
): PacketDeliveryResponse {
  return {
    revision: 1,
    snapshot: null,
    deliveryId: "delivery",
    packetId: "packet",
    deliveryPath: "deferred",
    receiptVerified: false,
    outboxPending: false,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
    ...overrides,
  };
}

function activity(
  overrides: Partial<ActivityItemSnapshot>,
): ActivityItemSnapshot {
  return {
    deliveryId: "delivery",
    packetId: "packet",
    localDeviceId: "device",
    localDeviceGeneration: 1,
    direction: "outgoing",
    peerAccountId: "peer",
    deliveryRevision: 0,
    packetKind: "generic",
    contentType: "text/plain; charset=utf-8",
    byteCount: 4,
    createdAtMs: 1,
    state: "pending",
    localDelivery: null,
    ...overrides,
  };
}
