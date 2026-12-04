import { describe, expect, it } from "vitest";

import { parseScopedJoinRequestCounts, parseScopedPendingJoins } from "../../bridge/scopedJoinBridge";

import { diffScopedJoins, scopedJoinKey, scopedJoinsStore, type ScopedJoinsRead } from "./scopedJoins";

const A = "a".repeat(64);
const B = "b".repeat(64);
const C = "c".repeat(64);

function read(pending: [string, "waiting" | "declined"][], counts: [string, number][] = []): ScopedJoinsRead {
  return {
    pending: pending.map(([spaceId, status]) => ({ spaceId, spaceName: `Space ${spaceId[0]}`, requestedAtMs: 1, status, waitingForMember: false })),
    counts: counts.map(([spaceId, count]) => ({ spaceId, count })),
  };
}

describe("diffScopedJoins (#35, #36)", () => {
  it("says nothing on the first read", () => {
    expect(diffScopedJoins(null, read([[A, "waiting"]], [[B, 3]]), new Set())).toEqual([]);
  });

  it("tells a waiting request answered, unless the reader cancelled it here", () => {
    const before = read([[A, "waiting"], [B, "waiting"]]);
    expect(diffScopedJoins(before, read([]), new Set([`${B}:1`]))).toEqual([{ kind: "answered", spaceId: A, spaceName: "Space a" }]);
  });

  it("tells a request declined once, not again while it stays declined", () => {
    const declined = read([[A, "declined"]]);
    expect(diffScopedJoins(read([[A, "waiting"]]), declined, new Set())).toEqual([{ kind: "declined", spaceId: A, spaceName: "Space a" }]);
    expect(diffScopedJoins(declined, declined, new Set())).toEqual([]);
    // A dismissed refusal leaves without a word.
    expect(diffScopedJoins(declined, read([]), new Set())).toEqual([]);
  });

  it("tells more requests in a Space, never fewer", () => {
    const before = read([], [[A, 1], [B, 4]]);
    expect(diffScopedJoins(before, read([], [[A, 2], [B, 3], [C, 1]]), new Set())).toEqual([
      { kind: "requests", spaceId: A, count: 2 },
      { kind: "requests", spaceId: C, count: 1 },
    ]);
  });
});

describe("the join request bridges", () => {
  it("reads the pending joins and the counts, refusing a wrong status", () => {
    expect(parseScopedPendingJoins({ joins: [{ spaceId: A, spaceName: null, requestedAtMs: 5, status: "waiting", waitingForMember: true }] }))
      .toEqual([{ spaceId: A, spaceName: null, requestedAtMs: 5, status: "waiting", waitingForMember: true }]);
    expect(() => parseScopedPendingJoins({ joins: [{ spaceId: A, spaceName: null, requestedAtMs: 5, status: "approved", waitingForMember: false }] })).toThrow();
    expect(() => parseScopedPendingJoins({ joins: [{ spaceId: A, spaceName: null, requestedAtMs: 5, status: "waiting" }] })).toThrow();
    expect(parseScopedJoinRequestCounts({ counts: [{ spaceId: B, count: 2 }] })).toEqual([{ spaceId: B, count: 2 }]);
    expect(() => parseScopedJoinRequestCounts({ counts: [{ spaceId: B, count: -1 }] })).toThrow();
  });
});

it("cancellation suppression belongs to one request, not to its Space", () => {
  const old = read([[A, "waiting"]]);
  const next = { ...old, pending: old.pending.map(join => ({ ...join, requestedAtMs: 2 })) };
  const cancelled = new Set([scopedJoinKey(old.pending[0]!)]);
  expect(next.pending.filter(join => !cancelled.has(scopedJoinKey(join)))).toHaveLength(1);
  expect(diffScopedJoins(next, read([]), cancelled)).toEqual([{ kind: "answered", spaceId: A, spaceName: "Space a" }]);
});

describe("settling answered requests (the pending tile stays until the Space is listed)", () => {
  const join = { spaceId: A, spaceName: "Space a", requestedAtMs: 1, status: "waiting" as const, waitingForMember: false };

  it("keeps an answered request once, drops it when its Space arrives, and clears on a new account", () => {
    const store = scopedJoinsStore.getState();
    store.activate("acct");
    store.settle(join);
    store.settle({ ...join, requestedAtMs: 2 });
    expect(scopedJoinsStore.getState().settling).toHaveLength(1);
    store.unsettle(B);
    expect(scopedJoinsStore.getState().settling).toHaveLength(1);
    store.unsettle(A);
    expect(scopedJoinsStore.getState().settling).toEqual([]);
    store.settle(join);
    store.activate("other");
    expect(scopedJoinsStore.getState().settling).toEqual([]);
  });
});
