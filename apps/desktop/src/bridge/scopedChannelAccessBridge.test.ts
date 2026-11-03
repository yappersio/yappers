import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelAccess,
  scopedReplaceChannelAccess,
  scopedGrantChannelAccess,
  scopedRevokeChannelAccess,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedHistoryPolicy,
} from "./scopedChannelAccessBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const GRANT_ID = "3".repeat(64);
const ACCOUNT_ID = "4".repeat(64);
const MEMBERSHIP_OPERATION_ID = "5".repeat(64);
const ROLE_ID = "6".repeat(64);
const OPERATION_ID = "7".repeat(64);

const MEMBER: ScopedChannelGrantee = {
  kind: "member",
  accountId: ACCOUNT_ID,
  membershipOperationId: MEMBERSHIP_OPERATION_ID,
};
const ROLE: ScopedChannelGrantee = { kind: "role", roleId: ROLE_ID };

const MEMBER_GRANT = { grantId: GRANT_ID, grantee: MEMBER, mode: "read_write" };
const ROLE_GRANT = { grantId: "8".repeat(64), grantee: ROLE, mode: "read_only" };
const EVERYONE_GRANT = {
  grantId: "9".repeat(64),
  grantee: { kind: "everyone" },
  mode: "read_only",
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedChannelAccess", () => {
  it("pre-validates both ids before invoking", async () => {
    await expect(scopedChannelAccess("short", CHANNEL_ID)).rejects.toThrow("spaceId is invalid");
    await expect(scopedChannelAccess(SPACE_ID, "short")).rejects.toThrow("channelId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns every grant of each grantee kind in the backend's order", async () => {
    vi.mocked(invoke).mockResolvedValue({ grants: [MEMBER_GRANT, ROLE_GRANT, EVERYONE_GRANT] });
    const response = await scopedChannelAccess(SPACE_ID, CHANNEL_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_access", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
    expect(response).toEqual({ grants: [MEMBER_GRANT, ROLE_GRANT, EVERYONE_GRANT] });
  });

  it.each([
    ["extra top-level key", { grants: [], extra: true }],
    ["extra grant key", { grants: [{ ...MEMBER_GRANT, color: "red" }] }],
    ["bad grantId", { grants: [{ ...MEMBER_GRANT, grantId: "short" }] }],
    ["unknown mode", { grants: [{ ...MEMBER_GRANT, mode: "write_only" }] }],
    ["mode as its wire code", { grants: [{ ...MEMBER_GRANT, mode: 1 }] }],
    ["unknown grantee kind", { grants: [{ ...MEMBER_GRANT, grantee: { kind: "guest" } }] }],
    [
      "member grantee without its incarnation",
      { grants: [{ ...MEMBER_GRANT, grantee: { kind: "member", accountId: ACCOUNT_ID } }] },
    ],
    [
      "role grantee with an extra key",
      { grants: [{ ...ROLE_GRANT, grantee: { ...ROLE, name: "Writers" } }] },
    ],
    [
      "everyone grantee with an extra key",
      { grants: [{ ...EVERYONE_GRANT, grantee: { kind: "everyone", roleId: ROLE_ID } }] },
    ],
    ["bad role id", { grants: [{ ...ROLE_GRANT, grantee: { kind: "role", roleId: "x" } }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedChannelAccess(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});

describe("scopedGrantChannelAccess", () => {
  it.each([
    ["a member", MEMBER, "read_write"],
    ["a role", ROLE, "read_only"],
    ["everyone", { kind: "everyone" }, "read_only"],
  ] as const)("grants %s and answers the grant's own id", async (_label, grantee, mode) => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedGrantChannelAccess(SPACE_ID, CHANNEL_ID, grantee, mode, null);
    expect(invoke).toHaveBeenCalledWith("scoped_grant_channel_access", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      grantee,
      mode,
      history: null,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it.each(["all_retained", "from_grant"] as const)(
    "sends an explicit history choice %s",
    async (history) => {
      vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
      await scopedGrantChannelAccess(SPACE_ID, CHANNEL_ID, ROLE, "read_only", history);
      expect(invoke).toHaveBeenCalledWith("scoped_grant_channel_access", {
        spaceId: SPACE_ID,
        channelId: CHANNEL_ID,
        grantee: ROLE,
        mode: "read_only",
        history,
      });
    },
  );

  it("sends only a grantee's own keys", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await expect(
      scopedGrantChannelAccess(
        SPACE_ID,
        CHANNEL_ID,
        { ...ROLE, name: "Writers" } as unknown as ScopedChannelGrantee,
        "read_write",
        null,
      ),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ["a bad spaceId", "short", CHANNEL_ID, MEMBER, "read_write", null],
    ["a bad channelId", SPACE_ID, "short", MEMBER, "read_write", null],
    [
      "a member grantee with a bad account id",
      SPACE_ID,
      CHANNEL_ID,
      { ...MEMBER, accountId: "A".repeat(64) },
      "read_write",
      null,
    ],
    [
      "a role grantee with a bad id",
      SPACE_ID,
      CHANNEL_ID,
      { kind: "role", roleId: "" },
      "read_write",
      null,
    ],
    ["an unknown mode", SPACE_ID, CHANNEL_ID, ROLE, "admin", null],
    ["an unknown history", SPACE_ID, CHANNEL_ID, ROLE, "read_write", "forever"],
  ])("refuses %s before invoking", async (_label, spaceId, channelId, grantee, mode, history) => {
    await expect(
      scopedGrantChannelAccess(
        spaceId,
        channelId,
        grantee as ScopedChannelGrantee,
        mode as ScopedChannelMode,
        history as ScopedHistoryPolicy | null,
      ),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects a malformed response", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: "short" });
    await expect(
      scopedGrantChannelAccess(SPACE_ID, CHANNEL_ID, ROLE, "read_only", null),
    ).rejects.toThrow();
  });

  it("passes a backend refusal through untouched", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "scoped_rejected" });
    await expect(
      scopedGrantChannelAccess(SPACE_ID, CHANNEL_ID, ROLE, "read_only", null),
    ).rejects.toEqual({ code: "scoped_rejected" });
  });
});

describe("scopedRevokeChannelAccess", () => {
  it("pre-validates every id before invoking", async () => {
    await expect(scopedRevokeChannelAccess("short", CHANNEL_ID, GRANT_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedRevokeChannelAccess(SPACE_ID, "short", GRANT_ID)).rejects.toThrow(
      "channelId is invalid",
    );
    await expect(scopedRevokeChannelAccess(SPACE_ID, CHANNEL_ID, "short")).rejects.toThrow(
      "grantId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("revokes by grant id and answers the revocation's own id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedRevokeChannelAccess(SPACE_ID, CHANNEL_ID, GRANT_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_revoke_channel_access", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      grantId: GRANT_ID,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("passes a refusal for a grant that is no longer live through untouched", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "scoped_not_found" });
    await expect(scopedRevokeChannelAccess(SPACE_ID, CHANNEL_ID, GRANT_ID)).rejects.toEqual({
      code: "scoped_not_found",
    });
  });
});

it("encodes the checked replacement command and rejects malformed replacements before IPC", async () => {
  vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
  expect(await scopedReplaceChannelAccess(SPACE_ID, CHANNEL_ID, GRANT_ID, "read_only", "from_grant"))
    .toEqual({ operationId: OPERATION_ID });
  expect(invoke).toHaveBeenCalledWith("scoped_replace_channel_access", {
    spaceId: SPACE_ID, channelId: CHANNEL_ID, grantId: GRANT_ID, mode: "read_only", history: "from_grant",
  });
  vi.mocked(invoke).mockClear();
  await expect(scopedReplaceChannelAccess(SPACE_ID, CHANNEL_ID, "bad", "read_only", null)).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
});
