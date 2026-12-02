import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedMassDeny,
  scopedRecentJoins,
  scopedSetJoinGuard,
  scopedSendPacing,
  scopedSpaceBans,
  scopedSpaceModeration,
  scopedTimeOutMember,
  scopedUnbanMember,
  type ScopedOperationResponse,
} from "./scopedModerationBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const ACCOUNT_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const BAN_OPERATION_ID = "4".repeat(64);

type AccountWrite = (spaceId: string, accountId: string) => Promise<ScopedOperationResponse>;

/** Label, the Tauri command it invokes, and the wrapper itself. */
const ACCOUNT_WRITES: [string, string, AccountWrite][] = [
  ["scopedKickMember", "scoped_kick_member", scopedKickMember],
  ["scopedUnbanMember", "scoped_unban_member", scopedUnbanMember],
];

const OWNER_MODERATION = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: false,
  canPurge: true,
  canPrune: true,
  canSetNewMemberWait: true,
  newMemberWaitMinutes: 10,
  canTimeOut: false,
  canSetJoinGuard: false,
  lockdown: false,
  joinMaxJoins: 0,
  joinPerMinutes: 0,
  timedOut: [],
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedKickMember/scopedBanMember/scopedUnbanMember", () => {
  it.each(ACCOUNT_WRITES)("%s pre-validates both ids before invoking", async (_label, _command, write) => {
    await expect(write("bad", ACCOUNT_ID)).rejects.toThrow("spaceId is invalid");
    await expect(write(SPACE_ID, "A".repeat(64))).rejects.toThrow("accountId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each(ACCOUNT_WRITES)("%s invokes %s and returns the authored operation id", async (_label, command, write) => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await write(SPACE_ID, ACCOUNT_ID);
    expect(invoke).toHaveBeenCalledWith(command, { spaceId: SPACE_ID, accountId: ACCOUNT_ID });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("rejects a response with an extra key or a malformed operation id", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ operationId: OPERATION_ID, extra: true });
    await expect(scopedKickMember(SPACE_ID, ACCOUNT_ID)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValueOnce({ operationId: "short" });
    await expect(scopedBanMember(SPACE_ID, ACCOUNT_ID, null)).rejects.toThrow();
  });

  it("scopedBanMember invokes scoped_ban_member with its purge window, or none", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await expect(scopedBanMember(SPACE_ID, ACCOUNT_ID, null)).resolves.toEqual({ operationId: OPERATION_ID });
    expect(invoke).toHaveBeenLastCalledWith("scoped_ban_member", {
      spaceId: SPACE_ID,
      accountId: ACCOUNT_ID,
      purge: null,
    });
    await scopedBanMember(SPACE_ID, ACCOUNT_ID, "day");
    expect(invoke).toHaveBeenLastCalledWith("scoped_ban_member", {
      spaceId: SPACE_ID,
      accountId: ACCOUNT_ID,
      purge: "day",
    });
    await expect(scopedBanMember("bad", ACCOUNT_ID, null)).rejects.toThrow("spaceId is invalid");
  });
});

describe("the moderation pack", () => {
  it("reads who is timed out and the join guard from the standing", async () => {
    const standing = {
      ...OWNER_MODERATION,
      canTimeOut: true,
      canSetJoinGuard: true,
      lockdown: true,
      joinMaxJoins: 20,
      joinPerMinutes: 10,
      timedOut: [{ accountId: ACCOUNT_ID, untilMs: 9_000 }],
    };
    vi.mocked(invoke).mockResolvedValue(standing);
    await expect(scopedSpaceModeration(SPACE_ID)).resolves.toEqual(standing);
  });

  it("times a member out for one of the six lengths, or lifts it with null", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedTimeOutMember(SPACE_ID, ACCOUNT_ID, 300_000);
    expect(invoke).toHaveBeenLastCalledWith("scoped_time_out_member", {
      spaceId: SPACE_ID,
      accountId: ACCOUNT_ID,
      durationMs: 300_000,
    });
    await scopedTimeOutMember(SPACE_ID, ACCOUNT_ID, null);
    expect(invoke).toHaveBeenLastCalledWith("scoped_time_out_member", {
      spaceId: SPACE_ID,
      accountId: ACCOUNT_ID,
      durationMs: null,
    });
    vi.mocked(invoke).mockClear();
    await expect(scopedTimeOutMember(SPACE_ID, ACCOUNT_ID, 1_000)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("sets the join guard, a rate being both zero or both set", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedSetJoinGuard(SPACE_ID, true, 20, 10);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_join_guard", {
      spaceId: SPACE_ID,
      lockdown: true,
      maxJoins: 20,
      perMinutes: 10,
    });
    await scopedSetJoinGuard(SPACE_ID, false, 0, 0);
    vi.mocked(invoke).mockClear();
    await expect(scopedSetJoinGuard(SPACE_ID, false, 5, 0)).rejects.toThrow();
    await expect(scopedSetJoinGuard(SPACE_ID, false, 0, 5)).rejects.toThrow();
    await expect(scopedSetJoinGuard(SPACE_ID, false, 5, 1_441)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("mass-removes in one command and parses who was denied and who skipped", async () => {
    const other = "5".repeat(64);
    vi.mocked(invoke).mockResolvedValue({
      denied: [ACCOUNT_ID],
      skipped: [{ accountId: other, reason: "privileged" }],
    });
    await expect(scopedMassDeny(SPACE_ID, "ban", [ACCOUNT_ID, other])).resolves.toEqual({
      denied: [ACCOUNT_ID],
      skipped: [{ accountId: other, reason: "privileged" }],
    });
    expect(invoke).toHaveBeenLastCalledWith("scoped_mass_deny", {
      spaceId: SPACE_ID,
      action: "ban",
      accountIds: [ACCOUNT_ID, other],
    });
  });

  it.each([
    ["an unknown skip reason", { denied: [], skipped: [{ accountId: ACCOUNT_ID, reason: "whatever" }] }],
    ["an extra key", { denied: [], skipped: [], extra: 1 }],
    ["a bad denied id", { denied: ["short"], skipped: [] }],
  ])("rejects a mass removal answer with %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedMassDeny(SPACE_ID, "kick", [ACCOUNT_ID])).rejects.toThrow();
  });

  it("takes between 1 and 500 accounts", async () => {
    await expect(scopedMassDeny(SPACE_ID, "kick", [])).rejects.toThrow();
    await expect(scopedMassDeny(SPACE_ID, "kick", Array.from({ length: 501 }, () => ACCOUNT_ID))).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("asks for the joins of the last minutes, 1 to 1440", async () => {
    vi.mocked(invoke).mockResolvedValue({ accountIds: [ACCOUNT_ID] });
    await expect(scopedRecentJoins(SPACE_ID, 30)).resolves.toEqual([ACCOUNT_ID]);
    expect(invoke).toHaveBeenLastCalledWith("scoped_recent_joins", { spaceId: SPACE_ID, minutes: 30 });
    vi.mocked(invoke).mockClear();
    await expect(scopedRecentJoins(SPACE_ID, 0)).rejects.toThrow();
    await expect(scopedRecentJoins(SPACE_ID, 1_441)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedLeaveSpace", () => {
  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedLeaveSpace("not-a-space")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("invokes scoped_leave_space and returns the leave's operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedLeaveSpace(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_leave_space", { spaceId: SPACE_ID });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });
});

describe("scopedSpaceModeration", () => {
  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSpaceModeration("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the parsed standing", async () => {
    vi.mocked(invoke).mockResolvedValue(OWNER_MODERATION);
    const response = await scopedSpaceModeration(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_moderation", { spaceId: SPACE_ID });
    expect(response).toEqual(OWNER_MODERATION);
  });

  it("returns a member's standing", async () => {
    const standing = {
      canKick: false,
      canBan: false,
      canUnban: false,
      canLeave: true,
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
    };
    vi.mocked(invoke).mockResolvedValue(standing);
    await expect(scopedSpaceModeration(SPACE_ID)).resolves.toEqual(standing);
  });

  it.each([
    ["extra key", { ...OWNER_MODERATION, isOwner: true }],
    ["missing flag", { canKick: true, canBan: true, canUnban: true }],
    ["non-boolean flag", { ...OWNER_MODERATION, canLeave: "no" }],
    ["non-boolean purge flag", { ...OWNER_MODERATION, canPurge: 1 }],
    ["negative wait", { ...OWNER_MODERATION, newMemberWaitMinutes: -1 }],
    ["non-boolean lockdown", { ...OWNER_MODERATION, lockdown: "on" }],
    ["timed-out entry with an extra key", { ...OWNER_MODERATION, timedOut: [{ accountId: ACCOUNT_ID, untilMs: 5, by: 1 }] }],
    ["timed-out entry with a bad id", { ...OWNER_MODERATION, timedOut: [{ accountId: "short", untilMs: 5 }] }],
    ["timed-out list missing", { ...OWNER_MODERATION, timedOut: null }],
    ["the retired bans key", { ...OWNER_MODERATION, bans: [] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceModeration(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedSpaceBans", () => {
  const BAN = { accountId: ACCOUNT_ID, banOperationIds: [BAN_OPERATION_ID], bannedAtMs: 1_800_000_000_000, bannedByAccountId: OPERATION_ID };

  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSpaceBans("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the bans, with when and by whom where this device knows", async () => {
    vi.mocked(invoke).mockResolvedValue({
      bans: [BAN, { ...BAN, bannedAtMs: null, bannedByAccountId: null }],
    });
    await expect(scopedSpaceBans(SPACE_ID)).resolves.toEqual([
      BAN,
      { ...BAN, bannedAtMs: null, bannedByAccountId: null },
    ]);
    expect(invoke).toHaveBeenCalledWith("scoped_space_bans", { spaceId: SPACE_ID });
  });

  it.each([
    ["extra response key", { bans: [], extra: 1 }],
    ["bans not an array", { bans: null }],
    ["extra ban key", { bans: [{ ...BAN, at: 1 }] }],
    ["missing bannedAtMs", { bans: [{ accountId: ACCOUNT_ID, banOperationIds: [BAN_OPERATION_ID], bannedByAccountId: null }] }],
    ["bad accountId", { bans: [{ ...BAN, accountId: "short" }] }],
    ["bad banner id", { bans: [{ ...BAN, bannedByAccountId: "short" }] }],
    ["negative time", { bans: [{ ...BAN, bannedAtMs: -1 }] }],
    ["empty banOperationIds", { bans: [{ ...BAN, banOperationIds: [] }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceBans(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedSendPacing", () => {
  const PACING = {
    slowModeSeconds: 0,
    newMemberWaitMinutes: 0,
    exempt: false,
    wait: null,
    newcomerUntilMs: null,
  };
  const CHANNEL_ID = "5".repeat(64);

  it("reads an unfinished onboarding's wait, which the backend ends at u64::MAX", async () => {
    // JSON carries u64::MAX as 18446744073709551615, which a JS number holds as 2^64.
    vi.mocked(invoke).mockResolvedValue({
      ...PACING,
      wait: { pace: "onboardingPending", untilMs: 18_446_744_073_709_551_615 },
    });
    const pacing = await scopedSendPacing(SPACE_ID, CHANNEL_ID);
    expect(pacing.wait).toEqual({ pace: "onboardingPending", untilMs: Number.MAX_SAFE_INTEGER });
  });

  it("still refuses an unsafe end for every other wait", async () => {
    vi.mocked(invoke).mockResolvedValue({
      ...PACING,
      wait: { pace: "timedOut", untilMs: 18_446_744_073_709_551_615 },
    });
    await expect(scopedSendPacing(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});
