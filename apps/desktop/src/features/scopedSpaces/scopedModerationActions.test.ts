import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedSpaceModeration,
  scopedUnbanMember,
} from "../../bridge/scopedModerationBridge";
import { scopedAppointAdmin, scopedRemoveAdmin } from "../../bridge/scopedRolesBridge";
import { scopedListSpaces, scopedSpaceMembers } from "../../bridge/scopedSpacesBridge";

import {
  banScopedMemberAction,
  kickScopedMemberAction,
  leaveScopedSpaceAction,
  runScopedModerationAction,
  unbanScopedMemberAction,
} from "./scopedModerationActions";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
  scopedModerationKey,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedModerationBridge", () => ({
  scopedKickMember: vi.fn(),
  scopedBanMember: vi.fn(),
  scopedUnbanMember: vi.fn(),
  scopedLeaveSpace: vi.fn(),
  scopedSpaceModeration: vi.fn(),
}));
vi.mock("../../bridge/scopedRolesBridge", () => ({
  scopedSpaceRoles: vi.fn(),
  scopedDefineRole: vi.fn(),
  scopedUpdateRole: vi.fn(),
  scopedDeleteRole: vi.fn(),
  scopedAssignRole: vi.fn(),
  scopedUnassignRole: vi.fn(),
  scopedAppointAdmin: vi.fn(),
  scopedRemoveAdmin: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembers: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const MEMBER_ACCOUNT_ID = "b".repeat(64);
const OPERATION_ID = "c".repeat(64);
const OWNER = {
  accountId: "d".repeat(64),
  isOwner: true,
  isLocal: true,
  displayName: null,
  membershipOperationId: "e".repeat(64),
  isAdmin: false,
  roleIds: [],
  hasAvatar: false,
  profileRevision: null,
};
const OWNER_STANDING = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: false,
  bans: [],
};

beforeEach(() => {
  vi.mocked(scopedKickMember).mockReset();
  vi.mocked(scopedBanMember).mockReset();
  vi.mocked(scopedUnbanMember).mockReset();
  vi.mocked(scopedLeaveSpace).mockReset();
  vi.mocked(scopedSpaceModeration).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedSpaceMembers).mockReset();
  vi.mocked(scopedAppointAdmin).mockReset();
  vi.mocked(scopedRemoveAdmin).mockReset();
});

describe("kickScopedMemberAction", () => {
  it("kicks through the bridge, then refetches the member list only", async () => {
    vi.mocked(scopedKickMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceMembers).mockResolvedValue({ members: [OWNER] });
    const store = createScopedSpaceQueryStore();

    const result = await kickScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(scopedKickMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);
    expect(scopedSpaceMembers).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
    expect(result).toEqual({ ok: true });
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({
      kind: "members",
      status: "ready",
      members: [OWNER],
    });
  });

  it("surfaces the bridge's own error code without refetching", async () => {
    vi.mocked(scopedKickMember).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await kickScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedSpaceMembers).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});

describe("banScopedMemberAction", () => {
  it("bans through the bridge, then refetches the member list and the bans", async () => {
    const banned = {
      ...OWNER_STANDING,
      bans: [{ accountId: MEMBER_ACCOUNT_ID, banOperationIds: [OPERATION_ID] }],
    };
    vi.mocked(scopedBanMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceMembers).mockResolvedValue({ members: [OWNER] });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(banned);
    const store = createScopedSpaceQueryStore();

    const result = await banScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(scopedBanMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);
    expect(result).toEqual({ ok: true });
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({
      kind: "members",
      members: [OWNER],
    });
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({
      kind: "moderation",
      status: "ready",
      moderation: banned,
    });
  });
});

describe("unbanScopedMemberAction", () => {
  it("unbans through the bridge, then refetches the bans only", async () => {
    vi.mocked(scopedUnbanMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    const store = createScopedSpaceQueryStore();

    const result = await unbanScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(scopedUnbanMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);
    expect(scopedSpaceModeration).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedSpaceMembers).not.toHaveBeenCalled();
    expect(result).toEqual({ ok: true });
  });

  it("surfaces an unban with nothing to lift as its own code", async () => {
    vi.mocked(scopedUnbanMember).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    const result = await unbanScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_found" });
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
  });
});

describe("leaveScopedSpaceAction", () => {
  it("leaves through the bridge, then refetches the Space list only", async () => {
    vi.mocked(scopedLeaveSpace).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });
    const store = createScopedSpaceQueryStore();

    const result = await leaveScopedSpaceAction(store, SPACE_ID);

    expect(scopedLeaveSpace).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true });
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({
      kind: "spaceList",
      status: "ready",
      spaces: [],
    });
    expect(scopedSpaceMembers).not.toHaveBeenCalled();
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
  });
});

describe("runScopedModerationAction", () => {
  it("runs the action its confirmed target names", async () => {
    vi.mocked(scopedKickMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedBanMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedLeaveSpace).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceMembers).mockResolvedValue({ members: [OWNER] });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });
    const store = createScopedSpaceQueryStore();

    await runScopedModerationAction(store, SPACE_ID, {
      kind: "kick",
      accountId: MEMBER_ACCOUNT_ID,
    });
    expect(scopedKickMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);

    await runScopedModerationAction(store, SPACE_ID, {
      kind: "ban",
      accountId: MEMBER_ACCOUNT_ID,
    });
    expect(scopedBanMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);

    await runScopedModerationAction(store, SPACE_ID, { kind: "leave" });
    expect(scopedLeaveSpace).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedUnbanMember).not.toHaveBeenCalled();
  });

  // ADR 0055 plan slice S36b.
  it("runs the owner's confirmed Admin appointment and removal", async () => {
    vi.mocked(scopedAppointAdmin).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedRemoveAdmin).mockResolvedValue({ operationIds: [OPERATION_ID] });
    vi.mocked(scopedSpaceMembers).mockResolvedValue({ members: [OWNER] });
    const store = createScopedSpaceQueryStore();

    await expect(
      runScopedModerationAction(store, SPACE_ID, {
        kind: "appointAdmin",
        accountId: MEMBER_ACCOUNT_ID,
      }),
    ).resolves.toEqual({ ok: true });
    expect(scopedAppointAdmin).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);

    await expect(
      runScopedModerationAction(store, SPACE_ID, {
        kind: "removeAdmin",
        accountId: MEMBER_ACCOUNT_ID,
      }),
    ).resolves.toEqual({ ok: true });
    expect(scopedRemoveAdmin).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);
    expect(scopedSpaceMembers).toHaveBeenCalledTimes(2);
    expect(scopedKickMember).not.toHaveBeenCalled();
  });
});
