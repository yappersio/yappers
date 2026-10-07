import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  createSpaceShortCode,
  currentFriendShortCode,
  friendShortCode,
  joinSpaceByCode,
  requestFriendByCode,
  requestFriendFromSpace,
  revokeSpaceShortCode,
  rotateFriendShortCode,
  spaceShortCodes,
} from "./shortCodesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const ACCOUNT_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const SPACE_CODE = {
  code: "7K2P-9QXM",
  spaceId: SPACE_ID,
  inviteOperationId: null,
  expiresAtMs: 1_700_000_000_000,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the friend code", () => {
  it("reads and rotates the displayed code", async () => {
    vi.mocked(invoke).mockResolvedValue({ code: "4XH2K-9MQ7R" });
    await expect(friendShortCode()).resolves.toEqual({ code: "4XH2K-9MQ7R" });
    expect(invoke).toHaveBeenCalledWith("friend_short_code");
    await expect(rotateFriendShortCode()).resolves.toEqual({ code: "4XH2K-9MQ7R" });
    expect(invoke).toHaveBeenCalledWith("rotate_friend_short_code");
  });

  it("rejects a code outside the displayed friend-code form", async () => {
    vi.mocked(invoke).mockResolvedValue({ code: "7K2P-9QXM" });
    await expect(friendShortCode()).rejects.toThrow("code is invalid");
    vi.mocked(invoke).mockResolvedValue({ code: "4XH2K-9MQ7U" });
    await expect(friendShortCode()).rejects.toThrow("code is invalid");
  });
});

describe("the local current friend code", () => {
  it("reads a present or absent code with account ownership and calls only the local peek", async () => {
    for (const code of [null, "4XH2K-9MQ7R"]) {
      vi.mocked(invoke).mockResolvedValue({ accountId: ACCOUNT_ID, code });
      await expect(currentFriendShortCode(ACCOUNT_ID)).resolves.toEqual({ accountId: ACCOUNT_ID, code });
    }
    expect(invoke).toHaveBeenCalledWith("current_friend_short_code");
    expect(vi.mocked(invoke).mock.calls.every(([command]) => command === "current_friend_short_code")).toBe(true);
  });

  it("rejects another account's late answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ accountId: "f".repeat(64), code: "4XH2K-9MQ7R" });
    await expect(currentFriendShortCode(ACCOUNT_ID)).rejects.toThrow("account is stale");
  });

  it("rejects malformed local replies and invalid account ids before an IPC call", async () => {
    await expect(currentFriendShortCode("wrong")).rejects.toThrow("expectedAccountId is invalid");
    expect(invoke).not.toHaveBeenCalled();
    for (const response of [{ accountId: ACCOUNT_ID, code: "bad" },
      { accountId: ACCOUNT_ID }, { accountId: "wrong", code: null },
      { accountId: ACCOUNT_ID, code: null, secret: "unexpected" }]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(currentFriendShortCode(ACCOUNT_ID)).rejects.toThrow("invalid");
    }
  });
});

describe("Space codes", () => {
  it("creates a join-link code without a target and lists the live ones", async () => {
    vi.mocked(invoke).mockResolvedValue(SPACE_CODE);
    await expect(createSpaceShortCode(SPACE_ID)).resolves.toEqual(SPACE_CODE);
    expect(invoke).toHaveBeenCalledWith("create_space_short_code", {
      spaceId: SPACE_ID,
      targetAccountId: null,
    });
    const invite = { ...SPACE_CODE, code: "ABCD-EF01", inviteOperationId: OPERATION_ID };
    vi.mocked(invoke).mockResolvedValue({ codes: [SPACE_CODE, invite] });
    await expect(spaceShortCodes(SPACE_ID)).resolves.toEqual([SPACE_CODE, invite]);
    expect(invoke).toHaveBeenCalledWith("space_short_codes", { spaceId: SPACE_ID });
  });

  it("creates a code for one person's invite with the target account", async () => {
    const invite = { ...SPACE_CODE, code: "ABCD-EF01", inviteOperationId: OPERATION_ID };
    vi.mocked(invoke).mockResolvedValue(invite);
    await expect(createSpaceShortCode(SPACE_ID, ACCOUNT_ID)).resolves.toEqual(invite);
    expect(invoke).toHaveBeenCalledWith("create_space_short_code", {
      spaceId: SPACE_ID,
      targetAccountId: ACCOUNT_ID,
    });
  });

  it("refuses a target that is no account id before asking the backend", async () => {
    await expect(createSpaceShortCode(SPACE_ID, "nope")).rejects.toThrow("targetAccountId is invalid");
    await expect(createSpaceShortCode(SPACE_ID, "")).rejects.toThrow("targetAccountId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects a Space code with an extra field", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...SPACE_CODE, extra: 1 });
    await expect(createSpaceShortCode(SPACE_ID)).rejects.toThrow("shape is invalid");
  });

  it("revokes by the displayed code", async () => {
    vi.mocked(invoke).mockResolvedValue({ revoked: true });
    await expect(revokeSpaceShortCode("7K2P-9QXM")).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("revoke_space_short_code", { code: "7K2P-9QXM" });
  });
});

describe("requests and joins by code", () => {
  it("passes a friend code as typed with the reader's name", async () => {
    vi.mocked(invoke).mockResolvedValue({ snapshot: {} });
    await requestFriendByCode("4xh2k 9mq7r", "Ayla");
    expect(invoke).toHaveBeenCalledWith("request_friend_by_code", {
      code: "4xh2k 9mq7r",
      displayName: "Ayla",
    });
  });

  it("sends a Space member's request by Space and account", async () => {
    vi.mocked(invoke).mockResolvedValue({ snapshot: {} });
    await requestFriendFromSpace(SPACE_ID, ACCOUNT_ID, "Ayla");
    expect(invoke).toHaveBeenCalledWith("request_friend_from_space", {
      spaceId: SPACE_ID,
      accountId: ACCOUNT_ID,
      displayName: "Ayla",
    });
    await expect(requestFriendFromSpace(SPACE_ID, "nope", "Ayla")).rejects.toThrow("accountId is invalid");
  });

  it("joins by code with either outcome", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    await expect(joinSpaceByCode("7K2P-9QXM", "Ayla", "Hi")).resolves.toEqual({
      outcome: "requestPending",
      spaceId: SPACE_ID,
    });
    expect(invoke).toHaveBeenCalledWith("join_space_by_code", {
      code: "7K2P-9QXM",
      displayName: "Ayla",
      note: "Hi",
    });
    vi.mocked(invoke).mockResolvedValue({ outcome: "waiting", spaceId: SPACE_ID });
    await expect(joinSpaceByCode("7K2P-9QXM", null, null)).rejects.toThrow("outcome is invalid");
  });
});
