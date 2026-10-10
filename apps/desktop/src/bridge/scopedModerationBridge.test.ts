import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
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
  bans: [{ accountId: ACCOUNT_ID, banOperationIds: [BAN_OPERATION_ID] }],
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

  it("returns the parsed standing with its bans", async () => {
    vi.mocked(invoke).mockResolvedValue(OWNER_MODERATION);
    const response = await scopedSpaceModeration(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_moderation", { spaceId: SPACE_ID });
    expect(response).toEqual(OWNER_MODERATION);
  });

  it("returns a member's standing with no bans", async () => {
    const standing = {
      canKick: false,
      canBan: false,
      canUnban: false,
      canLeave: true,
      canPurge: false,
      canPrune: false,
      canSetNewMemberWait: false,
      newMemberWaitMinutes: 0,
      bans: [],
    };
    vi.mocked(invoke).mockResolvedValue(standing);
    await expect(scopedSpaceModeration(SPACE_ID)).resolves.toEqual(standing);
  });

  it.each([
    ["extra key", { ...OWNER_MODERATION, isOwner: true }],
    ["missing flag", { canKick: true, canBan: true, canUnban: true, bans: [] }],
    ["non-boolean flag", { ...OWNER_MODERATION, canLeave: "no" }],
    ["non-boolean purge flag", { ...OWNER_MODERATION, canPurge: 1 }],
    ["negative wait", { ...OWNER_MODERATION, newMemberWaitMinutes: -1 }],
    ["bans not an array", { ...OWNER_MODERATION, bans: null }],
    ["extra ban key", { ...OWNER_MODERATION, bans: [{ accountId: ACCOUNT_ID, banOperationIds: [BAN_OPERATION_ID], at: 1 }] }],
    ["bad ban accountId", { ...OWNER_MODERATION, bans: [{ accountId: "short", banOperationIds: [BAN_OPERATION_ID] }] }],
    ["empty banOperationIds", { ...OWNER_MODERATION, bans: [{ accountId: ACCOUNT_ID, banOperationIds: [] }] }],
    ["bad ban operation id", { ...OWNER_MODERATION, bans: [{ accountId: ACCOUNT_ID, banOperationIds: ["B".repeat(64)] }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceModeration(SPACE_ID)).rejects.toThrow();
  });
});
