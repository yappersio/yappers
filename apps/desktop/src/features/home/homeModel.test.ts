import { describe, expect, it } from "vitest";

import type { ActivityItemSnapshot } from "../../bridge/backend";
import { deriveHomeAttention, formatActivityTime, groupRecentActivity } from "./homeModel";

describe("Home attention", () => {
  it("stays absent when canonical state has no attention", () => {
    expect(
      deriveHomeAttention({
        pendingContacts: 0,
        contentStorageDegraded: false,
        networkState: "ready",
        refreshState: { kind: "idle" },
      }),
    ).toEqual([]);
  });

  it("keeps pending, degraded, runtime, and refresh truth distinct", () => {
    expect(
      deriveHomeAttention({
        pendingContacts: 2,
        contentStorageDegraded: true,
        networkState: "error",
        refreshState: { kind: "error", code: "snapshot_failed" },
      }),
    ).toEqual([
      { kind: "pending-relationships", count: 2 },
      { kind: "content-storage-degraded" },
      { kind: "network-state", state: "error" },
      { kind: "refresh-failed", code: "snapshot_failed" },
    ]);
  });
});

function delivery(id: string, peer: string, atMs: number,
  state: ActivityItemSnapshot["state"] = "received",
  direction: ActivityItemSnapshot["direction"] = "incoming"): ActivityItemSnapshot {
  // Only the fields the grouping reads; the rest of a delivery does not matter here.
  return { deliveryId: id, peerAccountId: peer, direction, createdAtMs: atMs,
    state } as ActivityItemSnapshot;
}

describe("Home recent activity", () => {
  it("folds one person's alike deliveries into one line with a count, newest first", () => {
    const groups = groupRecentActivity([
      delivery("1", "serhan", 10), delivery("2", "serhan", 30), delivery("3", "aiko", 20),
      delivery("4", "serhan", 40, "sent", "outgoing"), delivery("5", "serhan", 5),
    ], 6);
    expect(groups.map((group) => [group.peerAccountId, group.direction, group.count,
      group.latestMs])).toEqual([
      ["serhan", "outgoing", 1, 40], ["serhan", "incoming", 3, 30], ["aiko", "incoming", 1, 20],
    ]);
  });

  it("keeps at most the limit", () => {
    const items = ["a", "b", "c"].map((peer, index) => delivery(peer, peer, index));
    expect(groupRecentActivity(items, 2).map((group) => group.peerAccountId)).toEqual(["c", "b"]);
  });

  it("shows today's time of day and an older day's date", () => {
    const now = new Date(2026, 10, 5, 20, 0).getTime();
    expect(formatActivityTime(new Date(2026, 10, 5, 9, 7).getTime(), now, "en-GB")).toBe("09:07");
    expect(formatActivityTime(new Date(2026, 10, 3, 9, 7).getTime(), now, "en-GB")).toBe("3 Nov");
  });
});
