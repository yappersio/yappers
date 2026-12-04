import { friendFixture } from "./boundaryValidation.fixtures";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  createSpaceShortCode,
  rotateSpaceShortCode,
  currentFriendShortCode,
  friendShortCode,
  joinSpaceByCode,
  permanentFriendCode,
  requestFriendByCode,
  requestFriendFromSpace,
  resolveShortCode,
  revokeSpaceShortCode,
  rotateFriendShortCode,
  rotatePermanentFriendCode,
  spaceJoinLinkCode,
  spaceShortCodes,
} from "./shortCodesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const ACCOUNT_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const SPACE_CODE = {
  code: "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4",
  spaceId: SPACE_ID,
  inviteOperationId: null,
  expiresAtMs: 1_700_000_000_000,
  shortCode: "7K2P9-QXMAB",
  shortCodeLifetime: "week",
  shortCodeExpiresAtMs: 1_700_000_000_000,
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

describe("the permanent friend code", () => {
  const PERMANENT = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";

  it("reads and rotates the code as shared", async () => {
    vi.mocked(invoke).mockResolvedValue({ code: PERMANENT });
    await expect(permanentFriendCode()).resolves.toEqual({ code: PERMANENT });
    expect(invoke).toHaveBeenCalledWith("permanent_friend_code");
    await expect(rotatePermanentFriendCode()).resolves.toEqual({ code: PERMANENT });
    expect(invoke).toHaveBeenCalledWith("rotate_permanent_friend_code");
  });

  it("rejects a short code or a cut permanent one", async () => {
    for (const code of ["4XH2K-9MQ7R", PERMANENT.slice(0, -1), `${PERMANENT}A`, PERMANENT.toLowerCase(), "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB5", `yapcode1:${"A".repeat(71)}`]) {
      vi.mocked(invoke).mockResolvedValue({ code });
      await expect(permanentFriendCode()).rejects.toThrow("code is invalid");
    }
  });
});

describe("what a code stands for", () => {
  it("reads a friend preview with or without a name, and a Space preview", async () => {
    for (const [displayName, requestNeedsWork] of [["Ayla", false], [null, true]] as const) {
      vi.mocked(invoke).mockResolvedValue({ kind: "friend", accountId: ACCOUNT_ID, displayName, requestNeedsWork });
      await expect(resolveShortCode("4xh2k 9mq7r")).resolves.toEqual({
        kind: "friend",
        accountId: ACCOUNT_ID,
        displayName,
        requestNeedsWork,
      });
    }
    expect(invoke).toHaveBeenCalledWith("resolve_short_code", { code: "4xh2k 9mq7r" });
    vi.mocked(invoke).mockResolvedValue({ kind: "space_join", spaceId: SPACE_ID });
    await expect(resolveShortCode("7K2P9-QXMAB")).resolves.toEqual({
      kind: "space_join",
      spaceId: SPACE_ID,
    });
  });

  it("rejects a preview of another shape", async () => {
    for (const response of [
      { kind: "friend", accountId: "nope", displayName: null, requestNeedsWork: false },
      { kind: "friend", accountId: ACCOUNT_ID, displayName: "", requestNeedsWork: false },
      { kind: "friend", accountId: ACCOUNT_ID, displayName: null },
      { kind: "friend", accountId: ACCOUNT_ID, displayName: null, requestNeedsWork: 1 },
      { kind: "space_join", spaceId: SPACE_ID, extra: 1 },
      { kind: "unknown", spaceId: SPACE_ID },
    ]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(resolveShortCode("4XH2K-9MQ7R")).rejects.toThrow("invalid");
    }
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
      shortLifetime: null,
    });
    const invite = { ...SPACE_CODE, code: "YAPPERS:CEIRCEIRCEIRCEIRCEIRCEIRCE", inviteOperationId: OPERATION_ID };
    vi.mocked(invoke).mockResolvedValue({ codes: [SPACE_CODE, invite] });
    await expect(spaceShortCodes(SPACE_ID)).resolves.toEqual([SPACE_CODE, invite]);
    expect(invoke).toHaveBeenCalledWith("space_short_codes", { spaceId: SPACE_ID });
  });

  it("creates a code for one person's invite with the target account", async () => {
    const invite = { ...SPACE_CODE, code: "YAPPERS:CEIRCEIRCEIRCEIRCEIRCEIRCE", inviteOperationId: OPERATION_ID };
    vi.mocked(invoke).mockResolvedValue(invite);
    await expect(createSpaceShortCode(SPACE_ID, ACCOUNT_ID)).resolves.toEqual(invite);
    expect(invoke).toHaveBeenCalledWith("create_space_short_code", {
      spaceId: SPACE_ID,
      targetAccountId: ACCOUNT_ID,
      shortLifetime: null,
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
    await expect(revokeSpaceShortCode("YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4")).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("revoke_space_short_code", { code: "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4" });
    await expect(revokeSpaceShortCode("7K2P9-QXMAB")).rejects.toThrow("code is invalid");
  });

  it("reads a join link's code, which may live until revoked", async () => {
    const lasting = { ...SPACE_CODE, expiresAtMs: null };
    vi.mocked(invoke).mockResolvedValue(lasting);
    await expect(spaceJoinLinkCode(SPACE_ID, OPERATION_ID)).resolves.toEqual(lasting);
    expect(invoke).toHaveBeenCalledWith("space_join_link_code", {
      spaceId: SPACE_ID,
      linkOperationId: OPERATION_ID,
      shortLifetime: null,
    });
    await expect(spaceJoinLinkCode(SPACE_ID, "nope")).rejects.toThrow("linkOperationId is invalid");
  });

  it("rejects a Space code in the daily code's form", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...SPACE_CODE, code: "7K2P9-QXMAB" });
    await expect(createSpaceShortCode(SPACE_ID)).rejects.toThrow("code is invalid");
  });

  it("reads a short code that ended, keeping its lifetime, and refuses a malformed one", async () => {
    const ended = { ...SPACE_CODE, shortCode: null, shortCodeLifetime: "day", shortCodeExpiresAtMs: null };
    vi.mocked(invoke).mockResolvedValue(ended);
    await expect(createSpaceShortCode(SPACE_ID)).resolves.toEqual(ended);
    vi.mocked(invoke).mockResolvedValue({ ...SPACE_CODE, shortCode: "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4" });
    await expect(createSpaceShortCode(SPACE_ID)).rejects.toThrow("shortCode is invalid");
    vi.mocked(invoke).mockResolvedValue({ ...SPACE_CODE, shortCodeLifetime: "year" });
    await expect(createSpaceShortCode(SPACE_ID)).rejects.toThrow("shortCodeLifetime");
  });

  it("creates with a lifetime and rotates the short code", async () => {
    vi.mocked(invoke).mockResolvedValue(SPACE_CODE);
    await createSpaceShortCode(SPACE_ID, null, "never");
    expect(invoke).toHaveBeenCalledWith("create_space_short_code", {
      spaceId: SPACE_ID,
      targetAccountId: null,
      shortLifetime: "never",
    });
    await expect(rotateSpaceShortCode(SPACE_CODE.code, "month")).resolves.toEqual(SPACE_CODE);
    expect(invoke).toHaveBeenCalledWith("rotate_space_short_code", {
      code: SPACE_CODE.code,
      shortLifetime: "month",
    });
    await expect(rotateSpaceShortCode("7K2P9-QXMAB")).rejects.toThrow("code is invalid");
    await expect(
      rotateSpaceShortCode(SPACE_CODE.code, "year" as unknown as "day"),
    ).rejects.toThrow("shortLifetime");
  });
});

describe("requests and joins by code", () => {
  it("passes a friend code as typed with the reader's name and the previewed account", async () => {
    vi.mocked(invoke).mockResolvedValue(friendFixture);
    await requestFriendByCode("4xh2k 9mq7r", "Ayla", ACCOUNT_ID);
    expect(invoke).toHaveBeenCalledWith("request_friend_by_code", {
      code: "4xh2k 9mq7r",
      displayName: "Ayla",
      expectedAccountId: ACCOUNT_ID,
    });
    await expect(requestFriendByCode("4xh2k 9mq7r", "Ayla", "nope")).rejects.toThrow(
      "expectedAccountId is invalid",
    );
  });

  it("sends a Space member's request by Space and account", async () => {
    vi.mocked(invoke).mockResolvedValue(friendFixture);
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
    await expect(joinSpaceByCode("7K2P9-QXMAB", "Ayla", "Hi", SPACE_ID)).resolves.toEqual({
      outcome: "requestPending",
      spaceId: SPACE_ID,
    });
    expect(invoke).toHaveBeenCalledWith("join_space_by_code", {
      code: "7K2P9-QXMAB",
      displayName: "Ayla",
      note: "Hi",
      expectedSpaceId: SPACE_ID,
    });
    vi.mocked(invoke).mockResolvedValue({ outcome: "waiting", spaceId: SPACE_ID });
    await expect(joinSpaceByCode("7K2P9-QXMAB", null, null, SPACE_ID)).rejects.toThrow(
      "outcome is invalid",
    );
    await expect(joinSpaceByCode("7K2P9-QXMAB", null, null, "nope")).rejects.toThrow(
      "expectedSpaceId is invalid",
    );
  });
});
