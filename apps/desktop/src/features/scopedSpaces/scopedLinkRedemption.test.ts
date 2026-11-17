import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedRedeemInviteLink } from "../../bridge/scopedInvitesBridge";
import { scopedRedeemJoinLink } from "../../bridge/scopedJoinBridge";
import { joinSpaceByCode } from "../../bridge/shortCodesBridge";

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

vi.mock("../../bridge/shortCodesBridge", () => ({
  joinSpaceByCode: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);

beforeEach(() => {
  vi.mocked(scopedRedeemInviteLink).mockReset();
  vi.mocked(scopedRedeemJoinLink).mockReset();
  vi.mocked(joinSpaceByCode).mockReset();
});

describe("redeemScopedLinkText", () => {
  it("routes an invite-link prefix to scopedRedeemInviteLink and always reports joined", async () => {
    vi.mocked(scopedRedeemInviteLink).mockResolvedValue({ spaceId: SPACE_ID });

    const result = await redeemScopedLinkText("yapinvite1:Abc_123", "Display Name", null);

    expect(scopedRedeemInviteLink).toHaveBeenCalledWith("yapinvite1:Abc_123");
    expect(scopedRedeemJoinLink).not.toHaveBeenCalled();
    expect(result).toEqual({ outcome: "joined", spaceId: SPACE_ID });
  });

  it("routes a join-link prefix to scopedRedeemJoinLink, passing the display name and note through", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });

    const result = await redeemScopedLinkText("yapjoin1:Xyz_789", "My Name", "My note");

    expect(scopedRedeemJoinLink).toHaveBeenCalledWith("yapjoin1:Xyz_789", "My Name", "My note");
    expect(scopedRedeemInviteLink).not.toHaveBeenCalled();
    expect(result).toEqual({ outcome: "joined", spaceId: SPACE_ID });
  });

  it("strips a yapp.contact link to the raw link it carries", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });

    await redeemScopedLinkText("https://yapp.contact/#yapjoin1:Xyz_789", null, null);

    expect(scopedRedeemJoinLink).toHaveBeenCalledWith("yapjoin1:Xyz_789", null, null);
  });

  it("surfaces a join link's own requestPending outcome instead of joined", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({
      outcome: "requestPending",
      spaceId: SPACE_ID,
    });

    const result = await redeemScopedLinkText("yapjoin1:Xyz_789", null, null);

    expect(result).toEqual({ outcome: "requestPending", spaceId: SPACE_ID });
  });

  it("surfaces a queued join while nobody answered the link (#165)", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({
      outcome: "queued",
      spaceId: SPACE_ID,
    });

    const result = await redeemScopedLinkText("yapjoin1:Xyz_789", null, null);

    expect(result).toEqual({ outcome: "queued", spaceId: SPACE_ID });
  });

  it("trims surrounding whitespace before classifying the prefix", async () => {
    vi.mocked(scopedRedeemInviteLink).mockResolvedValue({ spaceId: SPACE_ID });

    await redeemScopedLinkText("  yapinvite1:Abc  ", null, null);

    expect(scopedRedeemInviteLink).toHaveBeenCalledWith("yapinvite1:Abc");
  });

  it("rejects unrecognized link text locally without calling either bridge function", async () => {
    const result = await redeemScopedLinkText("hubunknown:abc", null, null);

    expect(result).toEqual({ outcome: "error", errorCode: "scoped_invalid_input" });
    expect(scopedRedeemInviteLink).not.toHaveBeenCalled();
    expect(scopedRedeemJoinLink).not.toHaveBeenCalled();
  });

  it("surfaces the bridge's own error code when redemption fails", async () => {
    vi.mocked(scopedRedeemInviteLink).mockRejectedValue({ code: "scoped_not_found" });

    const result = await redeemScopedLinkText("yapinvite1:Abc", null, null);

    expect(result).toEqual({ outcome: "error", errorCode: "scoped_not_found" });
  });

  it("joins by a Space code in its displayed form, with either outcome, the display name and note", async () => {
    vi.mocked(joinSpaceByCode).mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });

    const result = await redeemScopedLinkText(" 7k2p9 qxmab ", "My Name", null, SPACE_ID);

    expect(joinSpaceByCode).toHaveBeenCalledWith("7K2P9-QXMAB", "My Name", null, SPACE_ID);
    expect(scopedRedeemInviteLink).not.toHaveBeenCalled();
    expect(scopedRedeemJoinLink).not.toHaveBeenCalled();
    expect(result).toEqual({ outcome: "requestPending", spaceId: SPACE_ID });
  });

  it("refuses code-like text of the wrong length as malformed without a call", async () => {
    const result = await redeemScopedLinkText("7K2P-9QXM", null, null, SPACE_ID);

    expect(result).toEqual({ outcome: "error", errorCode: "code_malformed" });
    expect(joinSpaceByCode).not.toHaveBeenCalled();
  });

  it("refuses a code that names no previewed Space without a call (R-FRIEND-1)", async () => {
    const result = await redeemScopedLinkText("7K2P9-QXMAB", null, null);

    expect(result).toEqual({ outcome: "error", errorCode: "code_target_changed" });
    expect(joinSpaceByCode).not.toHaveBeenCalled();
  });

  it("surfaces a code's own failure, such as an expired code", async () => {
    vi.mocked(joinSpaceByCode).mockRejectedValue({ code: "code_expired" });

    const result = await redeemScopedLinkText("7K2P9-QXMAB", null, null, SPACE_ID);

    expect(result).toEqual({ outcome: "error", errorCode: "code_expired" });
  });
});
