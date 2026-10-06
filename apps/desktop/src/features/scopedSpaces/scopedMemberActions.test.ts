import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedCancelInvite,
  scopedCreateInviteLink,
  scopedRedeemInviteLink,
} from "../../bridge/scopedInvitesBridge";
import { scopedRedeemJoinLink } from "../../bridge/scopedJoinBridge";
import { scopedListSpaces } from "../../bridge/scopedSpacesBridge";

import {
  cancelScopedInviteAction,
  createScopedInviteAction,
  redeemScopedLinkAction,
} from "./scopedMemberActions";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedInvitesBridge", () => ({
  scopedCreateInviteLink: vi.fn(),
  scopedCancelInvite: vi.fn(),
  scopedRedeemInviteLink: vi.fn(),
}));
vi.mock("../../bridge/scopedJoinBridge", () => ({
  scopedRedeemJoinLink: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const TARGET_ACCOUNT_ID = "b".repeat(64);
const INVITE_OPERATION_ID = "c".repeat(64);

beforeEach(() => {
  vi.mocked(scopedCreateInviteLink).mockReset();
  vi.mocked(scopedCancelInvite).mockReset();
  vi.mocked(scopedRedeemInviteLink).mockReset();
  vi.mocked(scopedRedeemJoinLink).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
});

describe("createScopedInviteAction", () => {
  it("calls the bridge with the Space id and target account id", async () => {
    vi.mocked(scopedCreateInviteLink).mockResolvedValue({
      linkText: "hubinvite1:Abc",
      inviteOperationId: INVITE_OPERATION_ID,
    });

    const result = await createScopedInviteAction(SPACE_ID, TARGET_ACCOUNT_ID);

    expect(scopedCreateInviteLink).toHaveBeenCalledWith(SPACE_ID, TARGET_ACCOUNT_ID);
    expect(result).toEqual({
      ok: true,
      linkText: "hubinvite1:Abc",
      inviteOperationId: INVITE_OPERATION_ID,
    });
  });

  it("surfaces the bridge's own error code", async () => {
    vi.mocked(scopedCreateInviteLink).mockRejectedValue({ code: "scoped_rejected" });

    const result = await createScopedInviteAction(SPACE_ID, TARGET_ACCOUNT_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
  });
});

describe("cancelScopedInviteAction", () => {
  it("calls the bridge with the Space id and invite operation id", async () => {
    vi.mocked(scopedCancelInvite).mockResolvedValue({ cancellationOperationId: "d".repeat(64) });

    const result = await cancelScopedInviteAction(SPACE_ID, INVITE_OPERATION_ID);

    expect(scopedCancelInvite).toHaveBeenCalledWith(SPACE_ID, INVITE_OPERATION_ID);
    expect(result).toEqual({ ok: true });
  });
});

describe("redeemScopedLinkAction", () => {
  it("does not start a list refresh when the redemption's owner expired during the wait", async () => {
    let resolve!: (value: { spaceId: string }) => void;
    let current = true;
    vi.mocked(scopedRedeemInviteLink).mockImplementation(() => new Promise((done) => { resolve = done; }));
    const store = createScopedSpaceQueryStore();
    const pending = redeemScopedLinkAction(store, "hubinvite1:Abc", null, null, () => current);
    current = false; resolve({ spaceId: SPACE_ID });
    await pending;
    expect(scopedListSpaces).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
  it("refreshes the Space list once redemption joins the account", async () => {
    vi.mocked(scopedRedeemInviteLink).mockResolvedValue({ spaceId: SPACE_ID });
    vi.mocked(scopedListSpaces).mockResolvedValue({
      spaces: [
        {
          spaceId: SPACE_ID,
          name: "Joined Space",
          ownerAccountId: TARGET_ACCOUNT_ID,
          isOwner: false,
          isMember: true,
          permissions: ["send_message", "view_channel"],
          isAdmin: false,
          channelCount: 0,
          avatar: null,
          archived: false,
          updateRequired: false,
        },
      ],
      syncing: [],
    });
    const store = createScopedSpaceQueryStore();

    const result = await redeemScopedLinkAction(store, "hubinvite1:Abc", null, null);

    expect(result).toEqual({ outcome: "joined", spaceId: SPACE_ID });
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    const entry = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(entry?.kind === "spaceList" ? entry.spaces[0]?.spaceId : null).toBe(SPACE_ID);
  });

  it("does not refetch the Space list for a pending join request", async () => {
    vi.mocked(scopedRedeemJoinLink).mockResolvedValue({
      outcome: "requestPending",
      spaceId: SPACE_ID,
    });
    const store = createScopedSpaceQueryStore();

    const result = await redeemScopedLinkAction(store, "hubjoin1:Abc", "Display Name", null);

    expect(result).toEqual({ outcome: "requestPending", spaceId: SPACE_ID });
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });
});
