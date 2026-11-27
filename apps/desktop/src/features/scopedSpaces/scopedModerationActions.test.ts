import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedMassDeny,
  scopedPurgeMember,
  scopedSpaceModeration,
  scopedTimeOutMember,
  scopedUnbanMember,
} from "../../bridge/scopedModerationBridge";
import { scopedAppointAdmin, scopedRemoveAdmin } from "../../bridge/scopedRolesBridge";
import { scopedListSpaces, scopedSpaceMembersPage } from "../../bridge/scopedSpacesBridge";

import {
  banScopedMemberAction,
  kickScopedMemberAction,
  leaveScopedSpaceAction,
  massDenyScopedMembersAction,
  moderationTargetListed,
  rosterStanding,
  runScopedModerationAction,
  timeOutScopedMemberAction,
  unbanScopedMemberAction,
} from "./scopedModerationActions";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
  scopedModerationKey,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { resetScopedMemberPaging, setScopedMemberPaging } from "./scopedMemberPaging";
import { CALL_NOT_ENDED } from "../calls/callImpact";

vi.mock("../../bridge/scopedModerationBridge", () => ({
  scopedKickMember: vi.fn(),
  scopedBanMember: vi.fn(),
  scopedPurgeMember: vi.fn(),
  scopedUnbanMember: vi.fn(),
  scopedLeaveSpace: vi.fn(),
  scopedMassDeny: vi.fn(),
  scopedTimeOutMember: vi.fn(),
  scopedSpaceModeration: vi.fn(),
  SCOPED_MASS_DENY_MAX: 500,
  SCOPED_MASS_DENY_SKIP_REASONS: ["notAllowed", "privileged", "notMember", "alreadyBanned"],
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
  scopedSpaceMembersPage: vi.fn(),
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
  photoHash: null,
  profileRevision: null,
  automated: false,
};
const OWNER_STANDING = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: false,
  canPurge: false,
  canPrune: false,
  canSetNewMemberWait: false,
  newMemberWaitMinutes: 0,
  canTimeOut: false,
  canSetJoinGuard: false,
  lockdown: false,
  joinMaxJoins: 0,
  joinPerMinutes: 0,
  timedOut: [],
  bans: [],
};

beforeEach(() => {
  vi.mocked(scopedKickMember).mockReset();
  vi.mocked(scopedBanMember).mockReset();
  vi.mocked(scopedUnbanMember).mockReset();
  vi.mocked(scopedLeaveSpace).mockReset();
  vi.mocked(scopedMassDeny).mockReset();
  vi.mocked(scopedTimeOutMember).mockReset();
  vi.mocked(scopedSpaceModeration).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedSpaceMembersPage).mockReset();
  vi.mocked(scopedAppointAdmin).mockReset();
  vi.mocked(scopedRemoveAdmin).mockReset();
});

describe("kickScopedMemberAction", () => {
  it("kicks through the bridge, then refetches the member list only", async () => {
    vi.mocked(scopedKickMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
    const store = createScopedSpaceQueryStore();

    const result = await kickScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID);

    expect(scopedKickMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID);
    expect(scopedSpaceMembersPage).toHaveBeenCalledWith(SPACE_ID, null, 500);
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
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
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
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(banned);
    const store = createScopedSpaceQueryStore();

    const result = await banScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID, null);

    expect(scopedBanMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, null);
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

describe("timeOutScopedMemberAction", () => {
  it("times the member out, then refetches the standing that lists who is in timeout", async () => {
    vi.mocked(scopedTimeOutMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    const store = createScopedSpaceQueryStore();

    const result = await timeOutScopedMemberAction(store, SPACE_ID, MEMBER_ACCOUNT_ID, 600_000);

    expect(scopedTimeOutMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, 600_000);
    expect(scopedSpaceModeration).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true });
  });

  it("lifts it early with null, and surfaces a refusal without refetching", async () => {
    vi.mocked(scopedTimeOutMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    const store = createScopedSpaceQueryStore();
    await runScopedModerationAction(store, SPACE_ID, { kind: "removeTimeout", accountId: MEMBER_ACCOUNT_ID });
    expect(scopedTimeOutMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, null);

    vi.mocked(scopedTimeOutMember).mockRejectedValue({ code: "scoped_rejected" });
    vi.mocked(scopedSpaceModeration).mockClear();
    const result = await runScopedModerationAction(
      store, SPACE_ID, { kind: "timeout", accountId: MEMBER_ACCOUNT_ID }, null, 3_600_000);
    expect(scopedTimeOutMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, 3_600_000);
    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
  });

  it("never turns a timeout without a length into its early end", async () => {
    vi.mocked(scopedTimeOutMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    await runScopedModerationAction(
      createScopedSpaceQueryStore(), SPACE_ID, { kind: "timeout", accountId: MEMBER_ACCOUNT_ID });
    expect(scopedTimeOutMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, 600_000);
  });
});

describe("massDenyScopedMembersAction", () => {
  it("sends the accounts in batches of 500, merges what came back, and refetches the list", async () => {
    vi.mocked(scopedMassDeny)
      .mockResolvedValueOnce({ denied: ["a1"], skipped: [{ accountId: "s1", reason: "privileged" }] })
      .mockResolvedValueOnce({ denied: ["a2"], skipped: [] });
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(OWNER_STANDING);
    const ids = Array.from({ length: 501 }, (_unused, index) => `${index}`.padStart(64, "0"));
    const store = createScopedSpaceQueryStore();

    const result = await massDenyScopedMembersAction(store, SPACE_ID, "ban", ids);

    expect(vi.mocked(scopedMassDeny).mock.calls.map((call) => (call[2] as string[]).length)).toEqual([500, 1]);
    expect(result).toEqual({
      ok: true,
      result: { denied: ["a1", "a2"], skipped: [{ accountId: "s1", reason: "privileged" }] },
    });
    expect(scopedSpaceMembersPage).toHaveBeenCalled();
    expect(scopedSpaceModeration).toHaveBeenCalled();
  });

  it("reports a refusal of the first batch, and refetches the standing for a ban only", async () => {
    vi.mocked(scopedMassDeny).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();
    await expect(massDenyScopedMembersAction(store, SPACE_ID, "kick", [MEMBER_ACCOUNT_ID])).resolves.toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();

    vi.mocked(scopedMassDeny).mockResolvedValue({ denied: [MEMBER_ACCOUNT_ID], skipped: [] });
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
    await massDenyScopedMembersAction(store, SPACE_ID, "kick", [MEMBER_ACCOUNT_ID]);
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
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
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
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
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(scopedSpaceModeration).not.toHaveBeenCalled();
  });

  it("ends the call held in the Space first, so the device never keeps a call in a Space it left", async () => {
    const order: string[] = [];
    const endCall = vi.fn(async () => {
      order.push("end");
      return true;
    });
    vi.mocked(scopedLeaveSpace).mockImplementation(async () => {
      order.push("leave");
      return { operationId: OPERATION_ID };
    });
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });

    await expect(leaveScopedSpaceAction(createScopedSpaceQueryStore(), SPACE_ID, endCall)).resolves.toEqual({
      ok: true,
    });

    expect(endCall).toHaveBeenCalledWith(SPACE_ID);
    expect(order).toEqual(["end", "leave"]);
  });

  it("leaves nothing while the call would not end, and says so with a code of its own", async () => {
    const store = createScopedSpaceQueryStore();

    await expect(leaveScopedSpaceAction(store, SPACE_ID, async () => false)).resolves.toEqual({
      ok: false,
      errorCode: CALL_NOT_ENDED,
    });
    expect(scopedLeaveSpace).not.toHaveBeenCalled();
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });

  it("is the leave a confirmed target runs, so every entry point ends the call first", async () => {
    vi.mocked(scopedLeaveSpace).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });

    // No call is held in the tests' voice session, so the default ending finds nothing to end.
    await expect(
      runScopedModerationAction(createScopedSpaceQueryStore(), SPACE_ID, { kind: "leave" }),
    ).resolves.toEqual({ ok: true });
  });
});

describe("moderationTargetListed", () => {
  const base = { requestGeneration: 1, errorCode: null } as const;
  const space = {
    spaceId: SPACE_ID,
    name: "Film Club",
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: [],
    isAdmin: false,
    channelCount: 0,
    avatar: null,
    archived: false,
    updateRequired: false,
  };

  function seed(status: "ready" | "refreshing" = "ready", withMember = true, withSpace = true, complete = true) {
    const store = createScopedSpaceQueryStore();
    resetScopedMemberPaging();
    setScopedMemberPaging(SPACE_ID, { next: complete ? null : "f".repeat(64), total: 900, bots: 0 });
    store.getState().replace(scopedMembersKey(SPACE_ID), {
      ...base,
      kind: "members",
      status,
      spaceId: SPACE_ID,
      members: withMember ? [{ ...OWNER, accountId: MEMBER_ACCOUNT_ID, isOwner: false }] : [],
    });
    store.getState().replace(SCOPED_SPACE_LIST_KEY, {
      ...base,
      kind: "spaceList",
      status,
      syncing: [],
      spaces: withSpace ? [space] : [],
    });
    return store;
  }

  const kick = { kind: "kick", accountId: MEMBER_ACCOUNT_ID } as const;

  it("holds while the lists have not settled, since they say nothing yet", () => {
    expect(moderationTargetListed(createScopedSpaceQueryStore(), SPACE_ID, kick)).toBe(true);
    expect(moderationTargetListed(seed("refreshing", false, false), SPACE_ID, kick)).toBe(true);
    expect(moderationTargetListed(seed("refreshing", false, false), SPACE_ID, { kind: "leave" })).toBe(true);
  });

  it("follows the settled member list for a kick and the Admin changes", () => {
    for (const kind of ["kick", "appointAdmin", "removeAdmin"] as const) {
      const target = { kind, accountId: MEMBER_ACCOUNT_ID };
      expect(moderationTargetListed(seed(), SPACE_ID, target)).toBe(true);
      expect(moderationTargetListed(seed("ready", false), SPACE_ID, target)).toBe(false);
      expect(moderationTargetListed(seed(), SPACE_ID, { ...target, accountId: "f".repeat(64) })).toBe(false);
    }
  });

  it("never takes a member the loaded pages do not hold yet for gone (R5-C-01)", () => {
    for (const kind of ["kick", "appointAdmin", "removeAdmin"] as const) {
      const target = { kind, accountId: "f".repeat(64) };
      expect(moderationTargetListed(seed("ready", true, true, false), SPACE_ID, target)).toBe(true);
      expect(moderationTargetListed(seed("ready", true, true, true), SPACE_ID, target)).toBe(false);
    }
    resetScopedMemberPaging();
  });

  it("follows the settled Space list for a leave", () => {
    expect(moderationTargetListed(seed(), SPACE_ID, { kind: "leave" })).toBe(true);
    expect(moderationTargetListed(seed("ready", true, false), SPACE_ID, { kind: "leave" })).toBe(false);
  });

  it("never waits on a member for a ban, which needs none", () => {
    const ban = { kind: "ban", accountId: MEMBER_ACCOUNT_ID } as const;
    expect(moderationTargetListed(seed("ready", false), SPACE_ID, ban)).toBe(true);
  });
});

describe("runScopedModerationAction", () => {
  it("runs the action its confirmed target names", async () => {
    vi.mocked(scopedKickMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedBanMember).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedLeaveSpace).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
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
    expect(scopedBanMember).toHaveBeenCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, null);
    await runScopedModerationAction(store, SPACE_ID, { kind: "ban", accountId: MEMBER_ACCOUNT_ID }, "week");
    expect(scopedBanMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, "week");

    await runScopedModerationAction(store, SPACE_ID, { kind: "leave" });
    expect(scopedLeaveSpace).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedUnbanMember).not.toHaveBeenCalled();
  });

  // P-MODERATION-SCALE: a purge runs with the window its confirmation chose, the last hour by default.
  it("runs a confirmed purge with its window", async () => {
    vi.mocked(scopedPurgeMember).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();
    const target = { kind: "purge", accountId: MEMBER_ACCOUNT_ID } as const;
    await expect(runScopedModerationAction(store, SPACE_ID, target)).resolves.toEqual({ ok: true });
    expect(scopedPurgeMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, "hour");
    await runScopedModerationAction(store, SPACE_ID, target, "all");
    expect(scopedPurgeMember).toHaveBeenLastCalledWith(SPACE_ID, MEMBER_ACCOUNT_ID, "all");
  });

  // ADR 0055 plan slice S36b.
  it("runs the owner's confirmed Admin appointment and removal", async () => {
    vi.mocked(scopedAppointAdmin).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedRemoveAdmin).mockResolvedValue({ operationIds: [OPERATION_ID] });
    vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [OWNER], next: null, total: 1, bots: 0 });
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
    expect(scopedSpaceMembersPage).toHaveBeenCalledTimes(2);
    expect(scopedKickMember).not.toHaveBeenCalled();
  });
});

describe("rosterStanding", () => {
  const row = { ...OWNER, accountId: MEMBER_ACCOUNT_ID, isOwner: false };

  it("is the row while listed, gone only from a complete list, else unknown", () => {
    expect(rosterStanding([row], false, MEMBER_ACCOUNT_ID)).toBe(row);
    expect(rosterStanding([row], true, MEMBER_ACCOUNT_ID)).toBe(row);
    expect(rosterStanding([row], true, "f".repeat(64))).toBe("departed");
    expect(rosterStanding([row], false, "f".repeat(64))).toBe("unknown");
    expect(rosterStanding(null, true, "f".repeat(64))).toBe("unknown");
  });
});
