import { describe, expect, it } from "vitest";

import type { ActivityItemSnapshot } from "../../bridge/backend";
import {
  filterLoadedActivity,
  initialActivityFilters,
} from "./activityFilters";

describe("filterLoadedActivity", () => {
  const items = [
    item("outgoing-pending", "outgoing", "generic", "pending"),
    item("incoming-friend", "incoming", "friend_decision", "received"),
    item("outgoing-failed", "outgoing", "friend_decision", "failed"),
  ];

  it("preserves backend order while filtering loaded safe rows", () => {
    expect(
      filterLoadedActivity(items, {
        ...initialActivityFilters,
        direction: "outgoing",
      }).map((entry) => entry.deliveryId),
    ).toEqual(["outgoing-pending", "outgoing-failed"]);
  });

  it("separates delivery and friend-control metadata", () => {
    expect(
      filterLoadedActivity(items, {
        ...initialActivityFilters,
        kind: "friend-control",
      }).map((entry) => entry.deliveryId),
    ).toEqual(["incoming-friend", "outgoing-failed"]);
  });

  it("limits attention to backend-confirmed user actions, not waiting states", () => {
    expect(
      filterLoadedActivity(items, {
        ...initialActivityFilters,
        needsAttention: true,
      }).map((entry) => entry.deliveryId),
    ).toEqual(["outgoing-failed"]);
  });
});

function item(
  deliveryId: string,
  direction: ActivityItemSnapshot["direction"],
  packetKind: ActivityItemSnapshot["packetKind"],
  state: ActivityItemSnapshot["state"],
): ActivityItemSnapshot {
  return {
    deliveryId,
    packetId: `packet-${deliveryId}`,
    localDeviceId: "device",
    localDeviceGeneration: 1,
    direction,
    peerAccountId: "peer",
    deliveryRevision: 1,
    packetKind,
    contentType: "text/plain; charset=utf-8",
    byteCount: 1,
    createdAtMs: 1,
    state,
    localDelivery: null,
    issue: { reason: state === "failed" ? "delivery_stopped" : "confirmation_pending", source: "local_state",
      retryAvailable: state === "pending", cancelAvailable: state === "pending",
      needsUserAction: state === "failed", recovery: state === "failed" ? "open_conversation" : "wait" },
  };
}
