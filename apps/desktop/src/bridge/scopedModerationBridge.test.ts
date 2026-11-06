import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedSpaceBans,
  scopedSpaceModeration,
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
