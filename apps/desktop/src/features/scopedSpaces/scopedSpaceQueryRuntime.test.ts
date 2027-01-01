import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  coalesceLoad,
  flightOf,
  isLatestGeneration,
  loadInFlight,
  nextRequestGeneration,
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
  SCOPED_LOAD_MIN_GAP_MS,
  SCOPED_SPACE_LIST_KEY,
} from "./scopedSpaceQueryRuntime";

describe("nextRequestGeneration", () => {
  it("returns strictly increasing, unique values", () => {
    const first = nextRequestGeneration();
    const second = nextRequestGeneration();
    const third = nextRequestGeneration();
    expect(second).toBeGreaterThan(first);
    expect(third).toBeGreaterThan(second);
  });
});

describe("isLatestGeneration", () => {
  it("is true only while the entry's generation matches, and false once something newer replaces it", () => {
    const store = createScopedSpaceQueryStore();
    const generation = nextRequestGeneration();
    store.getState().replace("key", {
      kind: "spaceList",
      status: "loading",
      spaces: [],
      syncing: [],
      requestGeneration: generation,
      errorCode: null,
    });
    expect(isLatestGeneration(store, "key", generation)).toBe(true);

    const newerGeneration = nextRequestGeneration();
    store.getState().replace("key", {
      kind: "spaceList",
      status: "loading",
      spaces: [],
      syncing: [],
      requestGeneration: newerGeneration,
      errorCode: null,
    });
    expect(isLatestGeneration(store, "key", generation)).toBe(false);
    expect(isLatestGeneration(store, "key", newerGeneration)).toBe(true);
  });

  it("is false for a key with no entry at all", () => {
    const store = createScopedSpaceQueryStore();
    expect(isLatestGeneration(store, "missing", nextRequestGeneration())).toBe(false);
  });
});

describe("key builders", () => {
  const spaceId = "a".repeat(64);
  const channelId = "b".repeat(64);

  it("build the expected, distinct keys", () => {
    expect(SCOPED_SPACE_LIST_KEY).toBe("spaceList");
    expect(scopedChannelsKey(spaceId)).toBe(`channels:${spaceId}`);
    expect(scopedMembersKey(spaceId)).toBe(`members:${spaceId}`);
    expect(scopedJoinRequestsKey(spaceId)).toBe(`joinRequests:${spaceId}`);
    expect(scopedModerationKey(spaceId)).toBe(`moderation:${spaceId}`);
    expect(scopedRolesKey(spaceId)).toBe(`roles:${spaceId}`);
    expect(scopedChannelMessagesKey(spaceId, channelId)).toBe(`messages:${spaceId}:${channelId}`);
    expect(scopedChannelAccessKey(spaceId, channelId)).toBe(
      `channelAccess:${spaceId}:${channelId}`,
    );
  });

  it("never collide across resource kinds for the same spaceId", () => {
    const keys = [
      SCOPED_SPACE_LIST_KEY,
      scopedChannelsKey(spaceId),
      scopedMembersKey(spaceId),
      scopedJoinRequestsKey(spaceId),
      scopedModerationKey(spaceId),
      scopedRolesKey(spaceId),
      scopedChannelMessagesKey(spaceId, channelId),
      scopedChannelAccessKey(spaceId, channelId),
    ];
    expect(new Set(keys).size).toBe(keys.length);
  });
});

describe("coalesceLoad", () => {
  const KEY = scopedChannelMessagesKey("a".repeat(64), "b".repeat(64));
  const LOAD_MS = 50;
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  /** A load that takes `LOAD_MS` and notes when it started. */
  function slowLoad() {
    const started: number[] = [];
    const load = async () => {
      started.push(Date.now());
      await new Promise((resolve) => setTimeout(resolve, LOAD_MS));
    };
    return { started, load };
  }

  it("settles a caller with the first load begun after it, while events keep asking for more", async () => {
    const store = createScopedSpaceQueryStore();
    const { started, load } = slowLoad();
    void coalesceLoad(store, KEY, load);
    // A change notice every 20 ms, without an end.
    const notices = setInterval(() => void coalesceLoad(store, KEY, load), 20);
    await vi.advanceTimersByTimeAsync(10);
    const asked = Date.now();
    let settledAt: number | null = null;
    void coalesceLoad(store, KEY, load).then(() => { settledAt = Date.now(); });

    await vi.advanceTimersByTimeAsync(5_000);
    const qualifying = started.find((at) => at > asked)!;
    expect(settledAt).toBe(qualifying + LOAD_MS);
    expect(loadInFlight(store, KEY)).toBe(true);

    clearInterval(notices);
    const lastNotice = Date.now();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(loadInFlight(store, KEY)).toBe(false);
    // A load followed the last notice, and none came sooner after another than the gap.
    expect(started.at(-1)! + LOAD_MS).toBeGreaterThan(lastNotice);
    for (let index = 1; index < started.length; index += 1) {
      expect(started[index]! - started[index - 1]! - LOAD_MS).toBeGreaterThanOrEqual(SCOPED_LOAD_MIN_GAP_MS);
    }
  });

  it("counts a call made during the gap towards the load that follows it", async () => {
    const store = createScopedSpaceQueryStore();
    const { started, load } = slowLoad();
    void coalesceLoad(store, KEY, load);
    void coalesceLoad(store, KEY, load);
    await vi.advanceTimersByTimeAsync(LOAD_MS + 10);
    expect(started).toHaveLength(1);
    const during = coalesceLoad(store, KEY, load);
    expect(flightOf(store, KEY)).toBe(during);
    await vi.advanceTimersByTimeAsync(SCOPED_LOAD_MIN_GAP_MS + LOAD_MS);
    await during;
    expect(started).toHaveLength(2);
    expect(loadInFlight(store, KEY)).toBe(false);
  });

  it("still runs what was asked during a load that fails, and only that load's caller hears of it", async () => {
    const store = createScopedSpaceQueryStore();
    let runs = 0;
    const load = async () => {
      runs += 1;
      if (runs === 1) throw { code: "backend_unavailable" };
    };
    const first = coalesceLoad(store, "other", load);
    const second = coalesceLoad(store, "other", load);
    await expect(first).rejects.toEqual({ code: "backend_unavailable" });
    await expect(second).resolves.toBeUndefined();
    expect(runs).toBe(2);
  });
});
