import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedCancelInvite, scopedCreateInviteLink, scopedRedeemInviteLink } from "./scopedInvitesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const TARGET_ACCOUNT_ID = "2".repeat(64);
const INVITE_OPERATION_ID = "3".repeat(64);
const CANCELLATION_OPERATION_ID = "4".repeat(64);
const INVITE_LINK = `hubinvite1:${"A".repeat(50)}`;

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedCreateInviteLink", () => {
  it("pre-validates spaceId and targetAccountId before invoking", async () => {
    await expect(scopedCreateInviteLink("bad", TARGET_ACCOUNT_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedCreateInviteLink(SPACE_ID, "bad")).rejects.toThrow(
      "targetAccountId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the parsed link and invite operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({
      linkText: INVITE_LINK,
      inviteOperationId: INVITE_OPERATION_ID,
    });
    const response = await scopedCreateInviteLink(SPACE_ID, TARGET_ACCOUNT_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_create_invite_link", {
      spaceId: SPACE_ID,
      targetAccountId: TARGET_ACCOUNT_ID,
    });
    expect(response).toEqual({ linkText: INVITE_LINK, inviteOperationId: INVITE_OPERATION_ID });
  });

  it.each([
    ["wrong link prefix (a join link, not an invite link)", { linkText: `hubjoin1:${"A".repeat(50)}`, inviteOperationId: INVITE_OPERATION_ID }],
    ["extra key", { linkText: INVITE_LINK, inviteOperationId: INVITE_OPERATION_ID, extra: true }],
    ["bad inviteOperationId", { linkText: INVITE_LINK, inviteOperationId: "short" }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedCreateInviteLink(SPACE_ID, TARGET_ACCOUNT_ID)).rejects.toThrow();
  });
});

describe("scopedCancelInvite", () => {
  it("passes inviteOperationId through and returns the cancellation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ cancellationOperationId: CANCELLATION_OPERATION_ID });
    const response = await scopedCancelInvite(SPACE_ID, INVITE_OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_cancel_invite", {
      spaceId: SPACE_ID,
      inviteOperationId: INVITE_OPERATION_ID,
    });
    expect(response).toEqual({ cancellationOperationId: CANCELLATION_OPERATION_ID });
  });
});

describe("scopedRedeemInviteLink", () => {
  it("pre-validates the link text before invoking", async () => {
    await expect(scopedRedeemInviteLink("not-a-link")).rejects.toThrow("linkText is invalid");
    await expect(scopedRedeemInviteLink(`hubjoin1:${"A".repeat(50)}`)).rejects.toThrow(
      "linkText is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the joined space id", async () => {
    vi.mocked(invoke).mockResolvedValue({ spaceId: SPACE_ID });
    const response = await scopedRedeemInviteLink(INVITE_LINK);
    expect(invoke).toHaveBeenCalledWith("scoped_redeem_invite_link", { linkText: INVITE_LINK });
    expect(response).toEqual({ spaceId: SPACE_ID });
  });

  it("rejects a response with a malformed spaceId", async () => {
    vi.mocked(invoke).mockResolvedValue({ spaceId: "short" });
    await expect(scopedRedeemInviteLink(INVITE_LINK)).rejects.toThrow();
  });
});
