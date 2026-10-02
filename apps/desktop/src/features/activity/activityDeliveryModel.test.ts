import { describe, expect, it } from "vitest";
import type { ActivityItemSnapshot } from "../../bridge/backend";
import { activityDeliveryIssue, createActivityActionScope, groupWaitingActivity } from "./activityDeliveryModel";
import { activityNeedsAttention } from "./activityFilters";
import { createActivityStore } from "./activityStore";

const waiting = (id: string, peer = "sam"): ActivityItemSnapshot => ({
  deliveryId: id, packetId: id, localDeviceId: "device", localDeviceGeneration: 1,
  direction: "outgoing", peerAccountId: peer, deliveryRevision: 1, packetKind: "generic",
  contentType: "text/plain", byteCount: 1, createdAtMs: 100, state: "retrying",
  localDelivery: { attemptCount: 6, lastAttemptAtMs: 100, nextRetryAtMs: 200, terminalAtMs: null },
  issue: { reason: "confirmation_pending", source: "local_state", retryAvailable: true,
    cancelAvailable: true, needsUserAction: false, recovery: "wait" },
});

describe("Activity delivery facts", () => {
  it("folds six waiting DMs to one contact while retaining each cancellation target", () => {
    const items = Array.from({ length: 6 }, (_, i) => waiting(`message-${i}`));
    const grouped = groupWaitingActivity(items);
    expect(grouped).toHaveLength(1);
    expect(grouped[0]).toMatchObject({ kind: "waiting", peerAccountId: "sam" });
    if (grouped[0].kind === "waiting") expect(grouped[0].items.map(item => item.deliveryId)).toEqual(items.map(item => item.deliveryId));
    expect(items.some(activityNeedsAttention)).toBe(false);
  });
  it("does not hide a stopped delivery, inbound record or friend request in a waiting group", () => {
    const stopped = { ...waiting("stopped"), state: "failed" as const,
      issue: { ...waiting("stopped").issue!, needsUserAction: true, reason: "delivery_stopped" as const } };
    const items = [waiting("one"), stopped, { ...waiting("inbound"), direction: "incoming" as const },
      waiting("two"), { ...waiting("friend"), packetKind: "friend_request" as const }, waiting("other", "other-peer")];
    expect(groupWaitingActivity(items).map(entry => entry.kind === "delivery" ? entry.item.deliveryId : entry.items.map(item => item.deliveryId)))
      .toEqual([["one", "two"], "stopped", "inbound", "friend", "other"]);
    expect(activityNeedsAttention(stopped)).toBe(true);
  });
  it("keeps missing-receipt guidance calm and without a delivery retry", () => {
    const item = { ...waiting("receipt"), direction: "incoming" as const, state: "unavailable" as const,
      issue: { reason: "local_receipt_missing" as const, source: "local_state" as const,
        retryAvailable: false, cancelAvailable: false, needsUserAction: false, recovery: "check_other_device" as const } };
    expect(activityNeedsAttention(item)).toBe(false);
    expect(activityDeliveryIssue(item).retryAvailable).toBe(false);
  });
  it("never invents a reason or action for a legacy row with only Retrying or Unavailable", () => {
    const { issue: _, ...legacy } = waiting("legacy");
    expect(activityDeliveryIssue(legacy)).toMatchObject({ reason: "none", source: "unknown", retryAvailable: false, needsUserAction: false });
    expect(activityNeedsAttention({ ...legacy, state: "unavailable" })).toBe(false);
  });
});

describe("Activity action lifetime", () => {
  function session() {
    let account: string | null = "A";
    const listeners = new Set<() => void>();
    let targetCurrent = true;
    const scope = createActivityActionScope(() => account, listener => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => targetCurrent);
    return { scope, listeners, change(value: string | null) { account = value; for (const listener of listeners) listener(); }, close() { targetCurrent = false; } };
  }
  it("rejects an old A result after A to B to A, including a stale native refusal", () => {
    const { scope, change } = session(); change("B"); change("A"); expect(scope.isCurrent()).toBe(false); scope.dispose();
  });
  it("rejects lock/not-ready transitions even when the same account returns", () => {
    const { scope, change } = session(); change(null); change("A"); expect(scope.isCurrent()).toBe(false); scope.dispose();
  });
  it("rejects a closed or replaced target before the confirmed action runs", () => {
    const { scope, close } = session(); close(); expect(scope.isCurrent()).toBe(false); scope.dispose();
  });
  it("disposes its subscription and cannot re-enter after completion", () => {
    const { scope, listeners } = session(); expect(scope.isCurrent()).toBe(true); scope.dispose();
    expect(listeners.size).toBe(0); expect(scope.isCurrent()).toBe(false);
  });
  it("releases the old busy owner during a coalesced ABA without clearing a newly started action", () => {
    let account = "A";
    const listeners = new Set<() => void>();
    const oldOwner = {}, nextOwner = {};
    let activeOwner: object | null = oldOwner;
    const release = (owner: object) => { if (activeOwner === owner) activeOwner = null; };
    const scope = createActivityActionScope(() => account, listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
      () => true, () => release(oldOwner));
    account = "B"; for (const listener of listeners) listener();
    account = "A"; for (const listener of listeners) listener();
    expect(activeOwner).toBeNull();
    activeOwner = nextOwner;
    expect(scope.isCurrent()).toBe(false);
    release(oldOwner);
    expect(activeOwner).toBe(nextOwner);
    scope.dispose();
  });
});

describe("Exact retry result retention", () => {
  it("keeps receipt-settlement code 50 across query refresh without assigning it to another delivery", () => {
    const store = createActivityStore();
    const result = { kind: "retry" as const, completedAtMs: 300, outcome: { outcome: "still_waiting" as const,
      attemptedAtMs: 200, completedAtMs: 300, reason: "confirmation_unverified" as const,
      failureStage: "receipt_settlement" as const, failureCode: 50 } };
    store.getState().rememberAction("A:one", result);
    store.setState({ page: { ...store.getState().page, items: [{ ...waiting("one"), deliveryRevision: 2 }], responseRevision: 2 } });
    expect(store.getState().actionResults["A:one"]).toEqual(result);
    expect(store.getState().actionResults["A:two"]).toBeUndefined();
    expect(store.getState().actionResults["B:one"]).toBeUndefined();
  });
  it("bounds session results and resets them with Activity memory", () => {
    const store = createActivityStore();
    for (let i = 0; i < 101; i++) store.getState().rememberAction(String(i), { kind: "error", code: "unavailable", completedAtMs: i });
    expect(Object.keys(store.getState().actionResults)).toHaveLength(100);
    expect(store.getState().actionResults["0"]).toBeUndefined();
    store.getState().reset(); expect(store.getState().actionResults).toEqual({});
  });
});
