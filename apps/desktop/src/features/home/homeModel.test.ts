import { describe, expect, it } from "vitest";

import { deriveHomeAttention } from "./homeModel";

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
