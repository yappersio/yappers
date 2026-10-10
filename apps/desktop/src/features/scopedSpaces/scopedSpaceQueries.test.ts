import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelAccess,
  type ScopedChannelAccessGrant,
} from "../../bridge/scopedChannelAccessBridge";
import { scopedPendingJoinRequests } from "../../bridge/scopedJoinBridge";
import { scopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { scopedSpaceRoles, type ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import {
  scopedListSpaces,
  scopedSpaceChannels,
  scopedSpaceMembersPage,
  type ScopedSpaceSummary,
} from "../../bridge/scopedSpacesBridge";

import {
  fetchScopedChannelAccess,
  fetchScopedJoinRequests,
  fetchScopedSpaceChannels,
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
} from "./scopedSpaceQueries";
import {
  scopedChannelAccessKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
  SCOPED_SPACE_LIST_KEY,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { SCOPED_REFRESH_DELAY_MS, scopedRefreshVisible } from "./scopedRefreshPolicy";

afterEach(() => vi.useRealTimers());

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));
vi.mock("../../bridge/scopedJoinBridge", () => ({
  scopedPendingJoinRequests: vi.fn(),
}));
vi.mock("../../bridge/scopedModerationBridge", () => ({
  scopedSpaceModeration: vi.fn(),
}));
vi.mock("../../bridge/scopedRolesBridge", () => ({
  scopedSpaceRoles: vi.fn(),
}));
vi.mock("../../bridge/scopedChannelAccessBridge", () => ({
  scopedChannelAccess: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset();
  vi.mocked(scopedSpaceMembersPage).mockReset();
  vi.mocked(scopedPendingJoinRequests).mockReset();
  vi.mocked(scopedSpaceModeration).mockReset();
  vi.mocked(scopedSpaceRoles).mockReset();
  vi.mocked(scopedChannelAccess).mockReset();
});

describe("fetchScopedSpaceList", () => {
  it("writes a ready entry with the resolved spaces", async () => {
    const store = createScopedSpaceQueryStore();
    const space: ScopedSpaceSummary = {
      spaceId: SPACE_ID,
      name: "Design",
      ownerAccountId: null,
      isOwner: true,
      isMember: true,
      permissions: ["manage_roles", "view_channel"],
      isAdmin: false,
      channelCount: 0,
      avatar: null,
      archived: false,
      updateRequired: false,
    };
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [space], syncing: [] });
    await fetchScopedSpaceList(store);
    const entry = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(entry).toMatchObject({ kind: "spaceList", status: "ready", spaces: [space] });
  });

  it("carries the syncing entries, and keeps them through a refresh and a failure", async () => {
    const store = createScopedSpaceQueryStore();
    const syncing = [{ spaceId: "c".repeat(64), sinceMs: 5, state: "connecting" as const }];
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing });
    await fetchScopedSpaceList(store);
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({ status: "ready", syncing });
    vi.mocked(scopedListSpaces).mockRejectedValue({ code: "scoped_network_unavailable" });
    const refresh = fetchScopedSpaceList(store);
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({ status: "refreshing", refreshVisible: false, syncing });
    await refresh;
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({ status: "error", syncing });
  });

  it("writes an error entry, keeping prior data, on rejection", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedListSpaces).mockRejectedValue({ code: "scoped_network_unavailable" });
    await fetchScopedSpaceList(store);
    const entry = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(entry).toMatchObject({
      kind: "spaceList",
      status: "error",
      spaces: [],
      errorCode: "scoped_network_unavailable",
    });
  });

  it("discards a late response: an earlier-dispatched fetch that resolves after a newer one must not overwrite it", async () => {
    const store = createScopedSpaceQueryStore();
    const first = deferred<{ spaces: never[] }>();
    const second = deferred<{ spaces: never[] }>();
    vi.mocked(scopedListSpaces).mockReturnValueOnce(first.promise as never);
    vi.mocked(scopedListSpaces).mockReturnValueOnce(second.promise as never);

    const firstCall = fetchScopedSpaceList(store);
    const secondCall = fetchScopedSpaceList(store);

    // The second (newer) fetch resolves first...
    second.resolve({ spaces: [] });
    await secondCall;
    const afterSecond = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(afterSecond?.requestGeneration).toBeDefined();

    // ...then the first (now stale) fetch resolves. Its result must be
    // dropped rather than clobbering the newer entry.
    first.resolve({ spaces: [] });
    await firstCall;
    const afterFirst = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(afterFirst?.requestGeneration).toBe(afterSecond?.requestGeneration);
  });
});

describe("fetchScopedSpaceChannels", () => {
  it("writes channels and categories keyed by spaceId", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = {
      channelId: "b".repeat(64),
      name: "general",
      mode: "read_write" as const,
      channelType: "text" as const,
      isPrivate: false,
      unreadCount: 0,
      categoryId: null,
      topic: null,
      icon: null,
      pinnedCount: 0,
    };
    const category = { categoryId: "c".repeat(64), name: "Topics" };
    vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [channel], categories: [category] });
    await fetchScopedSpaceChannels(store, SPACE_ID);
    expect(store.getState().entries[scopedChannelsKey(SPACE_ID)]).toMatchObject({
      kind: "channels",
      spaceId: SPACE_ID,
      status: "ready",
      channels: [channel],
      categories: [category],
    });
  });

  it("coalesces a burst: one fetch in flight, then one trailing fetch for everything asked meanwhile", async () => {
    const store = createScopedSpaceQueryStore();
    const first = deferred<{ channels: never[]; categories: never[] }>();
    const trailing = deferred<{ channels: never[]; categories: never[] }>();
    vi.mocked(scopedSpaceChannels).mockReturnValueOnce(first.promise as never);
    vi.mocked(scopedSpaceChannels).mockReturnValueOnce(trailing.promise as never);

    const calls = [
      fetchScopedSpaceChannels(store, SPACE_ID),
      fetchScopedSpaceChannels(store, SPACE_ID),
      fetchScopedSpaceChannels(store, SPACE_ID),
    ];
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(1);
    first.resolve({ channels: [], categories: [] });
    await vi.waitFor(() => expect(scopedSpaceChannels).toHaveBeenCalledTimes(2));
    trailing.resolve({ channels: [], categories: [] });
    await Promise.all(calls);
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(2);
    expect(store.getState().entries[scopedChannelsKey(SPACE_ID)]?.status).toBe("ready");
  });
});

describe("fetchScopedSpaceMembers", () => {
  it("writes members keyed by spaceId and surfaces an error code on rejection", async () => {
    const store = createScopedSpaceQueryStore();
    const member = {
      accountId: "d".repeat(64),
      isOwner: true,
      isLocal: true,
      displayName: null,
      membershipOperationId: "e".repeat(64),
      isAdmin: false,
      roleIds: ["f".repeat(64)],
      hasAvatar: false,
      profileRevision: null,
    };
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [member], next: null, total: 1 });
    await fetchScopedSpaceMembers(store, SPACE_ID);
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({
      kind: "members",
      members: [member],
      status: "ready",
    });

    vi.mocked(scopedSpaceMembersPage).mockRejectedValue({ code: "scoped_not_member" });
    await fetchScopedSpaceMembers(store, SPACE_ID);
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({
      status: "error",
      errorCode: "scoped_not_member",
      // Prior data is retained rather than wiped on a refresh failure.
      members: [member],
    });
  });
});

describe("fetchScopedSpaceModeration", () => {
  it("writes the local account's standing keyed by spaceId and keeps it through a failed refresh", async () => {
    const store = createScopedSpaceQueryStore();
    const standing = {
      canKick: true,
      canBan: true,
      canUnban: true,
      canLeave: false,
      canPurge: false,
      canPrune: false,
      canSetNewMemberWait: false,
      newMemberWaitMinutes: 0,
      bans: [{ accountId: "d".repeat(64), banOperationIds: ["e".repeat(64)] }],
    };
    vi.mocked(scopedSpaceModeration).mockResolvedValue(standing);
    await fetchScopedSpaceModeration(store, SPACE_ID);
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({
      kind: "moderation",
      spaceId: SPACE_ID,
      status: "ready",
      moderation: standing,
    });

    vi.mocked(scopedSpaceModeration).mockRejectedValue({ code: "scoped_not_member" });
    await fetchScopedSpaceModeration(store, SPACE_ID);
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({
      status: "error",
      errorCode: "scoped_not_member",
      moderation: standing,
    });
  });

  it("holds no standing while the first fetch is in flight", () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSpaceModeration).mockReturnValue(new Promise<never>(() => {}));
    void fetchScopedSpaceModeration(store, SPACE_ID);
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({
      kind: "moderation",
      status: "loading",
      moderation: null,
    });
  });
});

// ADR 0055 plan slice S36b.
describe("fetchScopedSpaceRoles", () => {
  const moderators: ScopedRoleSummary = {
    roleId: "b".repeat(64),
    name: "Moderators",
    permissions: ["ban", "kick"],
    color: null,
    badge: null,
    hoist: false,
    memberCount: 1,
  };

  it("writes the Space's roles keyed by spaceId and keeps them through a failed refresh", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSpaceRoles).mockResolvedValue({ roles: [moderators] });
    await fetchScopedSpaceRoles(store, SPACE_ID);
    expect(scopedSpaceRoles).toHaveBeenCalledWith(SPACE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      kind: "roles",
      spaceId: SPACE_ID,
      status: "ready",
      roles: [moderators],
      errorCode: null,
    });

    vi.mocked(scopedSpaceRoles).mockRejectedValue({ code: "scoped_not_member" });
    await fetchScopedSpaceRoles(store, SPACE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      status: "error",
      errorCode: "scoped_not_member",
      roles: [moderators],
    });
  });

  it("marks a first fetch loading and delays the later refresh indicator over retained roles", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedSpaceRoles).mockReturnValue(new Promise<never>(() => {}));
    void fetchScopedSpaceRoles(store, SPACE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      kind: "roles",
      status: "loading",
      roles: [],
    });

    store.getState().replace(scopedRolesKey(SPACE_ID), {
      kind: "roles",
      spaceId: SPACE_ID,
      status: "ready",
      roles: [moderators],
      requestGeneration: 1,
      errorCode: null,
    });
    void fetchScopedSpaceRoles(store, SPACE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      status: "refreshing",
      refreshVisible: false,
      roles: [moderators],
    });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(scopedRefreshVisible(store.getState().entries[scopedRolesKey(SPACE_ID)])).toBe(true);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      status: "refreshing",
      roles: [moderators],
    });
  });

  it("never lets a late response overwrite the roles a newer fetch wrote", async () => {
    const store = createScopedSpaceQueryStore();
    const stale = deferred<{ roles: ScopedRoleSummary[] }>();
    const fresh = deferred<{ roles: ScopedRoleSummary[] }>();
    vi.mocked(scopedSpaceRoles).mockReturnValueOnce(stale.promise);
    vi.mocked(scopedSpaceRoles).mockReturnValueOnce(fresh.promise);

    const staleCall = fetchScopedSpaceRoles(store, SPACE_ID);
    const freshCall = fetchScopedSpaceRoles(store, SPACE_ID);
    fresh.resolve({ roles: [] });
    await freshCall;
    stale.resolve({ roles: [moderators] });
    await staleCall;

    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      status: "ready",
      roles: [],
    });
  });
});

describe("fetchScopedJoinRequests", () => {
  it("writes pending requests keyed by spaceId", async () => {
    const store = createScopedSpaceQueryStore();
    const request = {
      requesterAccountId: "f".repeat(64),
      linkOperationId: null,
      displayName: null,
      note: null,
      requestedAtMs: 1_737_000_000_000,
    };
    vi.mocked(scopedPendingJoinRequests).mockResolvedValue({ requests: [request] });
    await fetchScopedJoinRequests(store, SPACE_ID);
    expect(store.getState().entries[scopedJoinRequestsKey(SPACE_ID)]).toMatchObject({
      kind: "joinRequests",
      requests: [request],
      status: "ready",
    });
  });
});

// ADR 0055 plan slice S36c.
describe("fetchScopedChannelAccess", () => {
  const CHANNEL_ID = "b".repeat(64);
  const key = scopedChannelAccessKey(SPACE_ID, CHANNEL_ID);
  const everyone: ScopedChannelAccessGrant = {
    grantId: "1".repeat(64),
    grantee: { kind: "everyone" },
    mode: "read_only",
  };
  const writers: ScopedChannelAccessGrant = {
    grantId: "2".repeat(64),
    grantee: { kind: "role", roleId: "3".repeat(64) },
    mode: "read_write",
  };

  it("writes the channel's grants keyed by Space and channel and keeps them through a failed refresh", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelAccess).mockResolvedValueOnce({ grants: [everyone, writers] });
    await fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelAccess).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[key]).toMatchObject({
      kind: "channelAccess",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      status: "ready",
      grants: [everyone, writers],
      errorCode: null,
    });

    vi.mocked(scopedChannelAccess).mockRejectedValueOnce({ code: "scoped_rejected" });
    await fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[key]).toMatchObject({
      status: "error",
      grants: [everyone, writers],
      errorCode: "scoped_rejected",
    });
  });

  it("marks a first fetch loading and delays the later refresh indicator over retained grants", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelAccess).mockReturnValue(new Promise(() => {}));
    void fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[key]).toMatchObject({ status: "loading", grants: [] });

    store.getState().replace(key, {
      kind: "channelAccess",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      status: "ready",
      grants: [everyone],
      requestGeneration: 1,
      errorCode: null,
    });
    void fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[key]).toMatchObject({ status: "refreshing", refreshVisible: false, grants: [everyone] });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(scopedRefreshVisible(store.getState().entries[key])).toBe(true);
    expect(store.getState().entries[key]).toMatchObject({
      status: "refreshing",
      grants: [everyone],
    });
  });

  it("never lets a late response overwrite the grants a newer fetch wrote", async () => {
    const store = createScopedSpaceQueryStore();
    const stale = deferred<{ grants: ScopedChannelAccessGrant[] }>();
    const fresh = deferred<{ grants: ScopedChannelAccessGrant[] }>();
    vi.mocked(scopedChannelAccess).mockReturnValueOnce(stale.promise);
    vi.mocked(scopedChannelAccess).mockReturnValueOnce(fresh.promise);

    const staleCall = fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    const freshCall = fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    fresh.resolve({ grants: [writers] });
    await freshCall;
    stale.resolve({ grants: [everyone, writers] });
    await staleCall;

    expect(store.getState().entries[key]).toMatchObject({
      status: "ready",
      grants: [writers],
    });
  });

  it("keeps each channel's grants apart", async () => {
    const store = createScopedSpaceQueryStore();
    const otherChannelId = "c".repeat(64);
    vi.mocked(scopedChannelAccess).mockResolvedValueOnce({ grants: [everyone] });
    vi.mocked(scopedChannelAccess).mockResolvedValueOnce({ grants: [writers] });
    await fetchScopedChannelAccess(store, SPACE_ID, CHANNEL_ID);
    await fetchScopedChannelAccess(store, SPACE_ID, otherChannelId);
    expect(store.getState().entries[key]).toMatchObject({ grants: [everyone] });
    expect(
      store.getState().entries[scopedChannelAccessKey(SPACE_ID, otherChannelId)],
    ).toMatchObject({ channelId: otherChannelId, grants: [writers] });
  });
});
