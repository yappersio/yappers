import { beforeEach, describe, expect, it, vi } from "vitest";
import { scopedSpacesDashboard, type ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { SCOPED_SPACES_DASHBOARD_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { fetchScopedSpacesDashboard, leaseScopedSpacesDashboard } from "./scopedSpacesDashboardQuery";

vi.mock("../../bridge/scopedSpacesDashboardBridge", () => ({ scopedSpacesDashboard: vi.fn() }));
const account = "a".repeat(64);
function rows(unreadCount = 3): ScopedSpaceDashboard[] {
  return [{ spaceId: "b".repeat(64), memberCount: 2, onlineCount: null, unreadCount,
    mentionCount: 0, mentionsPartial: true, lastActivityMs: null, channels: [] }];
}
function held<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((complete) => { resolve = complete; });
  return { promise, resolve };
}
beforeEach(() => vi.mocked(scopedSpacesDashboard).mockReset());

describe("account-bound dashboard refresh", () => {
  it("does no dashboard read before activation or on unrelated uncached scoped invalidations", async () => {
    const store = createScopedSpaceQueryStore();
    await fetchScopedSpacesDashboard(store);
    store.getState().activateAccount(account);
    applyScopedInvalidation(store, [{ kind: "spacePresence", spaceId: "b".repeat(64) }]);
    expect(scopedSpacesDashboard).not.toHaveBeenCalled();
  });
  it("coalesces a burst to one in-flight and one trailing current summary", async () => {
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
    const first = held<ScopedSpaceDashboard[]>();
    vi.mocked(scopedSpacesDashboard).mockReturnValueOnce(first.promise).mockResolvedValue(rows(5));
    const flight = fetchScopedSpacesDashboard(store);
    // What is asked while a read runs shares the one trailing read, and settles with it.
    const trailing = fetchScopedSpacesDashboard(store);
    expect(fetchScopedSpacesDashboard(store)).toBe(trailing);
    first.resolve(rows()); await flight; await trailing;
    expect(scopedSpacesDashboard).toHaveBeenCalledTimes(2);
    expect(store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY]).toMatchObject({ status: "ready", spaces: rows(5) });
  });
  it("keeps last readable facts and uncertainty on failure until explicit retry succeeds", async () => {
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
    vi.mocked(scopedSpacesDashboard).mockResolvedValueOnce(rows()).mockRejectedValueOnce({ code: "scoped_storage_unavailable" }).mockResolvedValue(rows(6));
    await fetchScopedSpacesDashboard(store); await fetchScopedSpacesDashboard(store);
    expect(store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY]).toMatchObject({ status: "error", spaces: rows(), errorCode: "scoped_storage_unavailable" });
    await fetchScopedSpacesDashboard(store);
    expect(store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY]).toMatchObject({ status: "ready", spaces: rows(6), errorCode: null });
  });
  it("drops a delayed A response after A to B to A even when identity returns", async () => {
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
    const first = held<ScopedSpaceDashboard[]>();
    vi.mocked(scopedSpacesDashboard).mockReturnValue(first.promise);
    const flight = fetchScopedSpacesDashboard(store);
    store.getState().activateAccount("c".repeat(64)); store.getState().activateAccount(account);
    first.resolve(rows()); await flight;
    expect(store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY]).toBeUndefined();
  });
  it("refreshes a shown dashboard on presence and channel events without allocating a new resource", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
      vi.mocked(scopedSpacesDashboard).mockResolvedValue(rows());
      const release = leaseScopedSpacesDashboard(store);
      await vi.runAllTimersAsync();
      for (const scope of [{ kind: "spacePresence", spaceId: "b".repeat(64) },
        { kind: "spaceChannel", spaceId: "b".repeat(64), channelId: "d".repeat(64) }] as const) {
        applyScopedInvalidation(store, [scope]);
        await vi.runAllTimersAsync();
      }
      expect(scopedSpacesDashboard).toHaveBeenCalledTimes(3);
      expect(Object.keys(store.getState().entries)).toEqual([SCOPED_SPACES_DASHBOARD_KEY]);
      release();
    } finally {
      vi.useRealTimers();
    }
  });
});


describe("dashboard Space deltas at the account limit", () => {
  function population(): ScopedSpaceDashboard[] {
    return Array.from({ length: 200 }, (_, index) => ({ ...rows()[0], spaceId: (index + 1).toString(16).padStart(64, "0") }));
  }
  it("refreshes one named Space and preserves the other 199 cached objects", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
      const all = population(); const changed = { ...all[100], unreadCount: 7 };
      vi.mocked(scopedSpacesDashboard).mockResolvedValueOnce(all).mockResolvedValueOnce([changed]).mockResolvedValueOnce([]);
      const release = leaseScopedSpacesDashboard(store); await vi.runAllTimersAsync();
      applyScopedInvalidation(store, [{ kind: "spaceList" }, { kind: "spaceDashboard", spaceId: changed.spaceId }]);
      await vi.runAllTimersAsync();
      expect(scopedSpacesDashboard).toHaveBeenLastCalledWith(account, [changed.spaceId]);
      const entry = store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY];
      if (entry.kind !== "spacesDashboard") throw new Error("dashboard");
      expect(entry.spaces).toHaveLength(200);
      expect(entry.spaces.find((space) => space.spaceId === changed.spaceId)).toEqual(changed);
      for (const original of all.filter((space) => space.spaceId !== changed.spaceId)) {
        expect(entry.spaces.find((space) => space.spaceId === original.spaceId)).toBe(original);
      }
      applyScopedInvalidation(store, [{ kind: "space", spaceId: changed.spaceId }]); await vi.runAllTimersAsync();
      const departed = store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY];
      expect(departed).toMatchObject({ kind: "spacesDashboard", status: "ready" });
      if (departed.kind === "spacesDashboard") {
        expect(departed.spaces).toHaveLength(199);
        expect(departed.spaces.some((space) => space.spaceId === changed.spaceId)).toBe(false);
      }
      release();
    } finally { vi.useRealTimers(); }
  });
  it("keeps dirty Space identities that arrive during an in-flight delta", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
      const all = population(); const first = held<ScopedSpaceDashboard[]>();
      vi.mocked(scopedSpacesDashboard).mockResolvedValueOnce(all).mockReturnValueOnce(first.promise)
        .mockResolvedValueOnce([{ ...all[0], unreadCount: 8 }, { ...all[1], unreadCount: 9 }]);
      const release = leaseScopedSpacesDashboard(store); await vi.runAllTimersAsync();
      applyScopedInvalidation(store, [{ kind: "spacePresence", spaceId: all[0].spaceId }]);
      await vi.advanceTimersByTimeAsync(400);
      applyScopedInvalidation(store, [{ kind: "spaceDashboard", spaceId: all[1].spaceId }, { kind: "spaceDashboard", spaceId: all[0].spaceId }]);
      await vi.advanceTimersByTimeAsync(400);
      first.resolve([{ ...all[0], unreadCount: 4 }]);
      await vi.runAllTimersAsync();
      expect(scopedSpacesDashboard).toHaveBeenCalledTimes(3);
      expect(scopedSpacesDashboard).toHaveBeenLastCalledWith(account, expect.arrayContaining([all[0].spaceId, all[1].spaceId]));
      const entry = store.getState().entries[SCOPED_SPACES_DASHBOARD_KEY];
      if (entry.kind !== "spacesDashboard") throw new Error("dashboard");
      expect(entry.spaces.find((space) => space.spaceId === all[0].spaceId)?.unreadCount).toBe(8);
      expect(entry.spaces.find((space) => space.spaceId === all[1].spaceId)?.unreadCount).toBe(9);
      expect(entry.spaces).toHaveLength(200);
      release();
    } finally { vi.useRealTimers(); }
  });
  it("keeps an explicit global dashboard event global when a targeted event shares its batch", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore(); store.getState().activateAccount(account);
      vi.mocked(scopedSpacesDashboard).mockResolvedValue(rows());
      const release = leaseScopedSpacesDashboard(store); await vi.runAllTimersAsync();
      applyScopedInvalidation(store, [{ kind: "spacesDashboard" }, { kind: "spaceDashboard", spaceId: rows()[0].spaceId }]);
      await vi.runAllTimersAsync();
      expect(scopedSpacesDashboard).toHaveBeenLastCalledWith(account);
      release();
    } finally { vi.useRealTimers(); }
  });
});
