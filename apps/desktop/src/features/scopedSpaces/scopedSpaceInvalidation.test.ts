import { beforeEach, describe, expect, it, vi } from "vitest";

import type { InvalidationScope } from "../../bridge/stateEvents";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import {
  fetchScopedChannelAccess,
  fetchScopedJoinRequests,
  fetchScopedSpaceChannels,
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
  refreshScopedSpaceMemberRows,
} from "./scopedSpaceQueries";
import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import { streamers } from "../screenShare/streamersStore";
import {
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
  scopedVoiceParticipantsKey,
  SCOPED_SPACE_LIST_KEY,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";

vi.mock("./scopedSpaceQueries", () => ({
  fetchScopedSpaceList: vi.fn(),
  fetchScopedSpaceChannels: vi.fn(),
  fetchScopedSpaceMembers: vi.fn(),
  fetchScopedJoinRequests: vi.fn(),
  fetchScopedSpaceModeration: vi.fn(),
  fetchScopedSpaceRoles: vi.fn(),
  fetchScopedChannelAccess: vi.fn(),
  refreshScopedSpaceMemberRows: vi.fn(),
}));
vi.mock("./scopedChannelMessagesQuery", () => ({
  loadScopedChannelMessages: vi.fn(),
}));
vi.mock("./scopedVoiceParticipantsQuery", () => ({
  fetchScopedVoiceParticipants: vi.fn(),
}));
vi.mock("../screenShare/streamersStore", () => ({
  streamers: { refreshCached: vi.fn(), refreshAllCached: vi.fn() },
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

const readyList: ScopedQueryEntry = {
  kind: "spaceList",
  status: "ready",
  spaces: [],
  syncing: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyChannels: ScopedQueryEntry = {
  kind: "channels",
  spaceId: SPACE_ID,
  status: "ready",
  channels: [],
  categories: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyMembers: ScopedQueryEntry = {
  kind: "members",
  spaceId: SPACE_ID,
  status: "ready",
  members: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyJoinRequests: ScopedQueryEntry = {
  kind: "joinRequests",
  spaceId: SPACE_ID,
  status: "ready",
  requests: [],
  refusedCount: 0,
  lastRefusedAtMs: null,
  requestGeneration: 1,
  errorCode: null,
};
const readyModeration: ScopedQueryEntry = {
  kind: "moderation",
  spaceId: SPACE_ID,
  status: "ready",
  moderation: { canKick: false, canBan: false, canUnban: false, canLeave: true, canPurge: false, canPrune: false, canSetNewMemberWait: false, newMemberWaitMinutes: 0, canTimeOut: false, canSetJoinGuard: false, lockdown: false, joinMaxJoins: 0, joinPerMinutes: 0, timedOut: [] },
  requestGeneration: 1,
  errorCode: null,
};
const readyRoles: ScopedQueryEntry = {
  kind: "roles",
  spaceId: SPACE_ID,
  status: "ready",
  roles: [],
  offers: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyChannelAccess: ScopedQueryEntry = {
  kind: "channelAccess",
  spaceId: SPACE_ID,
  channelId: CHANNEL_ID,
  status: "ready",
  grants: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyVoiceParticipants: ScopedQueryEntry = {
  kind: "voiceParticipants",
  spaceId: SPACE_ID,
  channelId: CHANNEL_ID,
  status: "ready",
  participants: [],
  requestGeneration: 1,
  errorCode: null,
};
const readyMessages: ScopedQueryEntry = {
  kind: "messages",
  spaceId: SPACE_ID,
  channelId: CHANNEL_ID,
  status: "ready",
  messages: [],
  nextCursor: null,
  requestGeneration: 1,
  errorCode: null,
};

beforeEach(() => {
  vi.mocked(fetchScopedSpaceList).mockReset();
  vi.mocked(fetchScopedSpaceChannels).mockReset();
  vi.mocked(fetchScopedSpaceMembers).mockReset();
  vi.mocked(fetchScopedJoinRequests).mockReset();
  vi.mocked(fetchScopedSpaceModeration).mockReset();
  vi.mocked(fetchScopedSpaceRoles).mockReset();
  vi.mocked(fetchScopedChannelAccess).mockReset();
  vi.mocked(refreshScopedSpaceMemberRows).mockReset();
  vi.mocked(loadScopedChannelMessages).mockReset();
  vi.mocked(fetchScopedVoiceParticipants).mockReset();
  vi.mocked(streamers.refreshCached).mockReset();
  vi.mocked(streamers.refreshAllCached).mockReset();
});

describe("applyScopedInvalidation: per-scope refetch, cached entries only", () => {
  it("spaceList refetches the space list even when its entry is missing", () => {
    const store = createScopedSpaceQueryStore();
    applyScopedInvalidation(store, [{ kind: "spaceList" }]);
    expect(fetchScopedSpaceList).toHaveBeenCalledWith(store);

    store.getState().replace(SCOPED_SPACE_LIST_KEY, readyList);
    applyScopedInvalidation(store, [{ kind: "spaceList" }]);
    expect(fetchScopedSpaceList).toHaveBeenCalledWith(store);
  });

  it("space refetches both channels and members, each only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "space", spaceId: SPACE_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();

    store.getState().replace(scopedChannelsKey(SPACE_ID), readyChannels);
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();

    store.getState().replace(scopedMembersKey(SPACE_ID), readyMembers);
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceMembers).toHaveBeenCalledWith(store, SPACE_ID);
  });

  it("space also refetches the local account's moderation standing, only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "space", spaceId: SPACE_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();

    store.getState().replace(scopedModerationKey(SPACE_ID), readyModeration);
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceModeration).toHaveBeenCalledWith(store, SPACE_ID);
  });

  it("space also refetches the Space's roles, only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "space", spaceId: SPACE_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();

    store.getState().replace(scopedRolesKey(SPACE_ID), readyRoles);
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedSpaceRoles).toHaveBeenCalledWith(store, SPACE_ID);

    // Another Space's scope leaves this Space's roles alone.
    vi.mocked(fetchScopedSpaceRoles).mockReset();
    applyScopedInvalidation(store, [{ kind: "space", spaceId: CHANNEL_ID }]);
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
  });

  it("spaceMemberProfiles patches the named member rows and reloads no roles or other Space data", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(scopedChannelsKey(SPACE_ID), readyChannels);
    store.getState().replace(scopedMembersKey(SPACE_ID), readyMembers);
    store.getState().replace(scopedRolesKey(SPACE_ID), readyRoles);
    store.getState().replace(scopedModerationKey(SPACE_ID), readyModeration);
    const accountIds = ["c".repeat(64), "d".repeat(64)];
    applyScopedInvalidation(store, [{ kind: "spaceMemberProfiles", spaceId: SPACE_ID, accountIds }]);
    expect(refreshScopedSpaceMemberRows).toHaveBeenCalledWith(store, SPACE_ID, accountIds);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();

    // More cards than a scope names reload the member list alone.
    applyScopedInvalidation(store, [{ kind: "spaceMemberProfiles", spaceId: SPACE_ID, accountIds: null }]);
    expect(fetchScopedSpaceMembers).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
  });

  it("spaceMembers patches the named rows and nothing else", () => {
    const store = createScopedSpaceQueryStore();
    for (const [key, entry] of [
      [scopedMembersKey(SPACE_ID), readyMembers],
      [scopedRolesKey(SPACE_ID), readyRoles],
      [scopedChannelsKey(SPACE_ID), readyChannels],
      [scopedModerationKey(SPACE_ID), readyModeration],
    ] as const) {
      store.getState().replace(key, entry);
    }
    const accountIds = ["c".repeat(64), "d".repeat(64)];
    applyScopedInvalidation(store, [{ kind: "spaceMembers", spaceId: SPACE_ID, accountIds }]);
    expect(refreshScopedSpaceMemberRows).toHaveBeenCalledWith(store, SPACE_ID, accountIds);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();

    applyScopedInvalidation(store, [{ kind: "spaceMembers", spaceId: SPACE_ID, accountIds: null }]);
    expect(fetchScopedSpaceMembers).toHaveBeenCalledExactlyOnceWith(store, SPACE_ID);
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
  });

  it("spaceRoles refetches the roles alone", () => {
    const store = createScopedSpaceQueryStore();
    for (const [key, entry] of [
      [scopedRolesKey(SPACE_ID), readyRoles],
      [scopedMembersKey(SPACE_ID), readyMembers],
      [scopedChannelsKey(SPACE_ID), readyChannels],
      [scopedModerationKey(SPACE_ID), readyModeration],
    ] as const) {
      store.getState().replace(key, entry);
    }
    applyScopedInvalidation(store, [{ kind: "spaceRoles", spaceId: SPACE_ID }]);
    expect(fetchScopedSpaceRoles).toHaveBeenCalledExactlyOnceWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
  });

  it("spaceChannels refetches the channel list alone", () => {
    const store = createScopedSpaceQueryStore();
    for (const [key, entry] of [
      [scopedChannelsKey(SPACE_ID), readyChannels],
      [scopedMembersKey(SPACE_ID), readyMembers],
      [scopedRolesKey(SPACE_ID), readyRoles],
      [scopedModerationKey(SPACE_ID), readyModeration],
    ] as const) {
      store.getState().replace(key, entry);
    }
    applyScopedInvalidation(store, [{ kind: "spaceChannels", spaceId: SPACE_ID }]);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledExactlyOnceWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
  });

  it("spaceModeration refetches the moderation standing alone", () => {
    const store = createScopedSpaceQueryStore();
    for (const [key, entry] of [
      [scopedModerationKey(SPACE_ID), readyModeration],
      [scopedMembersKey(SPACE_ID), readyMembers],
      [scopedRolesKey(SPACE_ID), readyRoles],
      [scopedChannelsKey(SPACE_ID), readyChannels],
    ] as const) {
      store.getState().replace(key, entry);
    }
    applyScopedInvalidation(store, [{ kind: "spaceModeration", spaceId: SPACE_ID }]);
    expect(fetchScopedSpaceModeration).toHaveBeenCalledExactlyOnceWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
  });

  it("space also refetches the Space's pending join requests, only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "space", spaceId: SPACE_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedJoinRequests).not.toHaveBeenCalled();

    store.getState().replace(scopedJoinRequestsKey(SPACE_ID), readyJoinRequests);
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedJoinRequests).toHaveBeenCalledWith(store, SPACE_ID);
  });

  it("spaceChannel refetches that channel's message page only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID };
    applyScopedInvalidation(store, [scope]);
    expect(loadScopedChannelMessages).not.toHaveBeenCalled();

    store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), readyMessages);
    store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
    applyScopedInvalidation(store, [scope]);
    expect(loadScopedChannelMessages).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
  });

  it("spaceChannels also refetches the Space's cached message page when it is on screen (SPC-02)", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "spaceChannels", spaceId: SPACE_ID };
    applyScopedInvalidation(store, [scope]);
    expect(loadScopedChannelMessages).not.toHaveBeenCalled();

    store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), readyMessages);
    store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
    applyScopedInvalidation(store, [scope]);
    expect(loadScopedChannelMessages).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
  });

  // ADR 0055 plan slice S36c: a grant or revocation publishes the channel's
  // own scope, and no Space-wide one reaches its access list.
  it("spaceChannel refetches that channel's access list only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedChannelAccess).not.toHaveBeenCalled();

    store.getState().replace(scopedChannelAccessKey(SPACE_ID, CHANNEL_ID), readyChannelAccess);
    applyScopedInvalidation(store, [{ kind: "space", spaceId: SPACE_ID }]);
    expect(fetchScopedChannelAccess).not.toHaveBeenCalled();
    applyScopedInvalidation(store, [{ kind: "spaceChannel", spaceId: SPACE_ID, channelId: SPACE_ID }]);
    expect(fetchScopedChannelAccess).not.toHaveBeenCalled();

    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedChannelAccess).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
  });

  // Plan slice V9: a device joining, leaving or changing its flags in a
  // voice channel publishes that channel's scope.
  it("spaceChannel refetches that voice channel's participants only when cached", () => {
    const store = createScopedSpaceQueryStore();
    const scope: InvalidationScope = { kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID };
    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedVoiceParticipants).not.toHaveBeenCalled();

    store
      .getState()
      .replace(scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID), readyVoiceParticipants);
    applyScopedInvalidation(store, [{ kind: "space", spaceId: SPACE_ID }]);
    expect(fetchScopedVoiceParticipants).not.toHaveBeenCalled();

    applyScopedInvalidation(store, [scope]);
    expect(fetchScopedVoiceParticipants).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
  });

  // MC3 finding F1-d: a message publishes its channel's scope only.
  it("spaceChannel asks again who is live in that voice channel, where it was asked before", () => {
    const store = createScopedSpaceQueryStore();
    applyScopedInvalidation(store, [
      { kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID },
    ]);
    // The store decides whether the channel was read; the dispatcher only names it.
    expect(streamers.refreshCached).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    expect(streamers.refreshCached).toHaveBeenCalledTimes(1);
    applyScopedInvalidation(store, [{ kind: "space", spaceId: SPACE_ID }]);
    expect(streamers.refreshCached).toHaveBeenCalledTimes(1);
  });

  it("spaceChannel refreshes the unread counts, and a message touches no members, roles or moderation", () => {
    const store = createScopedSpaceQueryStore();
    for (const [key, entry] of [
      [scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), readyMessages],
      [scopedChannelsKey(SPACE_ID), readyChannels],
      [scopedMembersKey(SPACE_ID), readyMembers],
      [scopedRolesKey(SPACE_ID), readyRoles],
      [scopedModerationKey(SPACE_ID), readyModeration],
      [scopedJoinRequestsKey(SPACE_ID), readyJoinRequests],
    ] as const) {
      store.getState().replace(key, entry);
    }
    store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
    applyScopedInvalidation(store, [{ kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID }]);
    expect(loadScopedChannelMessages).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
    expect(fetchScopedJoinRequests).not.toHaveBeenCalled();
  });

  it("handles channel scopes first, and asks for each entry once per event", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), readyMessages);
    store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
    store.getState().replace(scopedChannelsKey(SPACE_ID), readyChannels);
    store.getState().replace(scopedMembersKey(SPACE_ID), readyMembers);
    const order: string[] = [];
    vi.mocked(loadScopedChannelMessages).mockImplementation(async () => void order.push("messages"));
    vi.mocked(fetchScopedSpaceChannels).mockImplementation(async () => void order.push("channels"));
    vi.mocked(fetchScopedSpaceMembers).mockImplementation(async () => void order.push("members"));
    applyScopedInvalidation(store, [
      { kind: "space", spaceId: SPACE_ID },
      { kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID },
    ]);
    expect(order).toEqual(["messages", "channels", "members"]);
  });

  it("ignores scope kinds this store caches no data for", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(SCOPED_SPACE_LIST_KEY, readyList);
    const nonScopedScopes: InvalidationScope[] = [
      { kind: "account" },
      { kind: "activity" },
      { kind: "conversation", peerAccountId: SPACE_ID },
      { kind: "delivery", peerAccountId: SPACE_ID, deliveryId: CHANNEL_ID },
    ];
    applyScopedInvalidation(store, nonScopedScopes);
    expect(fetchScopedSpaceList).not.toHaveBeenCalled();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpaceMembers).not.toHaveBeenCalled();
    expect(fetchScopedJoinRequests).not.toHaveBeenCalled();
    expect(fetchScopedSpaceModeration).not.toHaveBeenCalled();
    expect(fetchScopedSpaceRoles).not.toHaveBeenCalled();
    expect(fetchScopedChannelAccess).not.toHaveBeenCalled();
    expect(loadScopedChannelMessages).not.toHaveBeenCalled();
    expect(fetchScopedVoiceParticipants).not.toHaveBeenCalled();
  });
});

describe("applyScopedInvalidation: full refresh", () => {
  it("refetches every cached entry regardless of kind, ignoring scopes", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(SCOPED_SPACE_LIST_KEY, readyList);
    store.getState().replace(scopedChannelsKey(SPACE_ID), readyChannels);
    store.getState().replace(scopedMembersKey(SPACE_ID), readyMembers);
    store.getState().replace(scopedJoinRequestsKey(SPACE_ID), readyJoinRequests);
    store.getState().replace(scopedModerationKey(SPACE_ID), readyModeration);
    store.getState().replace(scopedRolesKey(SPACE_ID), readyRoles);
    store.getState().replace(scopedChannelAccessKey(SPACE_ID, CHANNEL_ID), readyChannelAccess);
    store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), readyMessages);
    store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
    store
      .getState()
      .replace(scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID), readyVoiceParticipants);

    applyScopedInvalidation(store, [], true);

    expect(fetchScopedSpaceList).toHaveBeenCalledWith(store);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceMembers).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedJoinRequests).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceModeration).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedSpaceRoles).toHaveBeenCalledWith(store, SPACE_ID);
    expect(fetchScopedChannelAccess).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
    expect(loadScopedChannelMessages).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
    expect(fetchScopedVoiceParticipants).toHaveBeenCalledWith(store, SPACE_ID, CHANNEL_ID);
  });

  it("asks again who is live in every voice channel that was asked about", () => {
    const store = createScopedSpaceQueryStore();
    applyScopedInvalidation(store, [], true);
    expect(streamers.refreshAllCached).toHaveBeenCalledOnce();
    expect(streamers.refreshCached).not.toHaveBeenCalled();
  });

  it("refetches the missing Space list on a full invalidation", () => {
    const store = createScopedSpaceQueryStore();
    applyScopedInvalidation(store, [{ kind: "spaceList" }], true);
    expect(fetchScopedSpaceList).toHaveBeenCalledWith(store);
  });
});
