import { describe, expect, it } from "vitest";

import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  isLatestGeneration,
  nextRequestGeneration,
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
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
