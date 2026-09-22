import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedRedeemInviteLink } from "../../bridge/scopedInvitesBridge";
import { scopedRedeemJoinLink } from "../../bridge/scopedJoinBridge";

import { redeemScopedLinkText } from "./scopedLinkRedemption";

vi.mock("../../bridge/scopedInvitesBridge", () => ({
  scopedCreateInviteLink: vi.fn(),
  scopedCancelInvite: vi.fn(),
  scopedRedeemInviteLink: vi.fn(),
}));
vi.mock("../../bridge/scopedJoinBridge", () => ({
  scopedJoinPolicy: vi.fn(),
  scopedSetJoinPolicy: vi.fn(),
  scopedCreateJoinLink: vi.fn(),
  scopedRedeemJoinLink: vi.fn(),
  scopedPendingJoinRequests: vi.fn(),
  scopedApproveJoinRequest: vi.fn(),
  scopedDenyJoinRequest: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);

beforeEach(() => {
  vi.mocked(scopedRedeemInviteLink).mockReset();
  vi.mocked(scopedRedeemJoinLink).mockReset();
});

describe("redeemScopedLinkText", () => {
  it("routes an invite-link prefix to scopedRedeemInviteLink and always reports joined", async () => {
    vi.mocked(scopedRedeemInviteLink).mockResolvedValue({ spaceId: SPACE_ID });

    const result = await redeemScopedLinkText("hubinvite1:Abc_123", "Display Name");

    expect(scopedRedeemInviteLink).toHaveBeenCalledWith("hubinvite1:Abc_123");
    expect(scopedRedeemJoinLink).not.toHaveBeenCalled();
    expect(result).toEqual({ outcome: "joined", spaceId: SPACE_ID });
  });

  it("routes a join-link prefix to scopedRedeemJoinLink, passing the display name through", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });

    const result = await redeemScopedLinkText("hubjoin1:Xyz_789", "My Name");

    expect(scopedRedeemJoinLink).toHaveBeenCalledWith("hubjoin1:Xyz_789", "My Name");
    expect(scopedRedeemInviteLink).not.toHaveBeenCalled();
    expect(result).toEqual({ outcome: "joined", spaceId: SPACE_ID });
  });

  it("surfaces a join link's own requestPending outcome instead of joined", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({
      outcome: "requestPending",
      spaceId: SPACE_ID,
    });

    const result = await redeemScopedLinkText("hubjoin1:Xyz_789", null);

    expect(result).toEqual({ outcome: "requestPending", spaceId: SPACE_ID });
  });

  it("trims surrounding whitespace before classifying the prefix", async () => {
    vi.mocked(scopedRedeemInviteLink).mockResolvedValue({ spaceId: SPACE_ID });

    await redeemScopedLinkText("  hubinvite1:Abc  ", null);

    expect(scopedRedeemInviteLink).toHaveBeenCalledWith("hubinvite1:Abc");
  });

  it("rejects unrecognized link text locally without calling either bridge function", async () => {
    const result = await redeemScopedLinkText("not-a-link", null);

    expect(result).toEqual({ outcome: "error", errorCode: "scoped_invalid_input" });
    expect(scopedRedeemInviteLink).not.toHaveBeenCalled();
    expect(scopedRedeemJoinLink).not.toHaveBeenCalled();
  });

  it("surfaces the bridge's own error code when redemption fails", async () => {
    vi.mocked(scopedRedeemInviteLink).mockRejectedValue({ code: "scoped_not_found" });

    const result = await redeemScopedLinkText("hubinvite1:Abc", null);

    expect(result).toEqual({ outcome: "error", errorCode: "scoped_not_found" });
  });
});
