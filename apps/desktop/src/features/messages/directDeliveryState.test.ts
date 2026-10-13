import { describe, expect, it } from "vitest";

import type { ActivityItemSnapshot, ConversationMessageSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { projectMessageDelivery } from "./deliveryProjector";
import { pendingDirectTick, projectedDirectTick, type DirectDeliveryLabel } from "./directDeliveryState";

const en = enCatalog.messages;
const tr = trCatalog.messages;

const message: ConversationMessageSnapshot = {
  direction: "outgoing",
  peerAccountId: "peer",
  deliveryId: "delivery",
  packetId: "packet",
  createdAtMs: 1,
  admittedAtMs: 2,
  archiveSeq: "3",
  text: "hello",
  replyTo: null,
  attachments: [],
};

function pending(mailboxStored: boolean): ActivityItemSnapshot {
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
    state: "retrying",
    localDelivery: {
      attemptCount: 2,
      lastAttemptAtMs: 5,
      nextRetryAtMs: 9,
      terminalAtMs: null,
      mailboxStored,
    },
    issue: { reason: "confirmation_pending", source: "local_state", retryAvailable: true,
      cancelAvailable: true, needsUserAction: false, recovery: "wait" },
  };
}

/** The label an own DM shows once the backend accepted it, from its Activity entry. */
function accepted(activity: ActivityItemSnapshot): DirectDeliveryLabel | undefined {
  return projectedDirectTick(projectMessageDelivery(message, undefined, [activity]).kind)?.label;
}

describe("direct message delivery labels (DM-7)", () => {
  it("never calls a row the send queue still holds a mailbox copy", () => {
    expect(pendingDirectTick("queued")).toEqual({ state: "queued", label: "waiting" });
    expect(en.deliveryTickLabel(pendingDirectTick("queued").label)).toBe("Waiting to send");
    expect(tr.deliveryTickLabel(pendingDirectTick("queued").label)).toBe("Gönderilmeyi bekliyor");
    expect(pendingDirectTick("sending").label).toBe("sending");
    expect(pendingDirectTick("sent").label).toBe("sending");
    expect(pendingDirectTick("failed")).toEqual({ state: "failed", label: "notSent" });
  });

  it("tells a delivery queued on this device from one a mailbox holds", () => {
    expect(accepted(pending(false))).toBe("queuedHere");
    expect(accepted(pending(true))).toBe("inMailbox");
    expect(en.deliveryTickLabel("queuedHere")).toBe("Queued on this device");
    expect(en.deliveryTickLabel("inMailbox")).toBe("In their mailbox");
  });

  it("names every state, delivered only with a receipt, in English and Turkish", () => {
    const labels: DirectDeliveryLabel[] = [
      "waiting",
      "sending",
      "notSent",
      "queuedHere",
      "inMailbox",
      "sent",
      "delivered",
      "notDelivered",
      "unknown",
    ];
    for (const catalog of [en, tr]) {
      const named = labels.map((label) => catalog.deliveryTickLabel(label));
      expect(new Set(named).size).toBe(labels.length);
      for (const label of labels) expect(catalog.deliveryTickDescription(label)).not.toBe("");
    }
    expect(projectedDirectTick("verified")).toEqual({ state: "delivered", label: "delivered" });
    expect(projectedDirectTick("sent")).toEqual({ state: "sent", label: "sent" });
    expect(projectedDirectTick("neutral")).toBeNull();
    expect(
      (["pending", "queued", "failed", "degraded"] as const).map(
        (kind) => projectedDirectTick(kind)?.label,
      ),
    ).not.toContain("delivered");
  });
});
