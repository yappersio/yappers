import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinLinks,
  scopedJoinLinkText,
  scopedPendingJoinRequests,
  scopedSetJoinPolicy,
  type ScopedJoinLinkSummary,
} from "../../bridge/scopedJoinBridge";

import {
  approveScopedJoinRequestAction,
  createScopedJoinLinkAction,
  denyScopedJoinRequestAction,
  INVITE_DIALOG_LINK_OPTIONS,
  inviteDialogJoinLinkAction,
  setScopedJoinPolicyAction,
} from "./scopedSpaceSettingsActions";
import { scopedJoinRequestsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedJoinBridge", () => ({
  scopedJoinPolicy: vi.fn(),
  scopedSetJoinPolicy: vi.fn(),
  scopedCreateJoinLink: vi.fn(),
  scopedJoinGuard: vi.fn(),
  scopedJoinLinks: vi.fn(),
  scopedJoinLinkText: vi.fn(),
  scopedRevokeJoinLink: vi.fn(),
  scopedRedeemJoinLink: vi.fn(),
  scopedPendingJoinRequests: vi.fn(),
  scopedApproveJoinRequest: vi.fn(),
  scopedDenyJoinRequest: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const REQUESTER_ACCOUNT_ID = "b".repeat(64);
const LINK_OPERATION_ID = "c".repeat(64);
const NOW_MS = 1_737_000_000_000;
const DAY_MS = 24 * 60 * 60 * 1000;
const LINK_OPTIONS = { expiresInMs: null, maxUses: 5, requiresApproval: true };
const DIALOG_LINK: ScopedJoinLinkSummary = {
  linkOperationId: LINK_OPERATION_ID,
  creatorAccountId: REQUESTER_ACCOUNT_ID,
  createdAtMs: NOW_MS - DAY_MS,
  expiresAtMs: NOW_MS + 2 * DAY_MS,
  maxUses: null,
  uses: 2,
  requiresApproval: false,
  admits: true,
  own: true,
};

beforeEach(() => {
  vi.mocked(scopedSetJoinPolicy).mockReset();
  vi.mocked(scopedCreateJoinLink).mockReset();
  vi.mocked(scopedJoinLinks).mockReset();
  vi.mocked(scopedJoinLinkText).mockReset();
  vi.mocked(scopedPendingJoinRequests).mockReset();
  vi.mocked(scopedApproveJoinRequest).mockReset();
  vi.mocked(scopedDenyJoinRequest).mockReset();
});

describe("setScopedJoinPolicyAction", () => {
  it("calls the bridge with the Space id and the chosen policy", async () => {
    vi.mocked(scopedSetJoinPolicy).mockResolvedValue({ operationId: "o".repeat(64) });

    const result = await setScopedJoinPolicyAction(SPACE_ID, "approval");

    expect(scopedSetJoinPolicy).toHaveBeenCalledWith(SPACE_ID, "approval");
    expect(result).toEqual({ ok: true });
  });

  it("surfaces the bridge's own error code", async () => {
    vi.mocked(scopedSetJoinPolicy).mockRejectedValue({ code: "scoped_not_member" });

    const result = await setScopedJoinPolicyAction(SPACE_ID, "open");

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_member" });
  });
});

describe("createScopedJoinLinkAction", () => {
  it("calls the bridge with the Space id and options and returns the link text and its operation", async () => {
    vi.mocked(scopedCreateJoinLink).mockResolvedValue({
      linkText: "yapjoin1:Abc",
      linkOperationId: LINK_OPERATION_ID,
    });

    const result = await createScopedJoinLinkAction(SPACE_ID, LINK_OPTIONS);

    expect(scopedCreateJoinLink).toHaveBeenCalledWith(SPACE_ID, LINK_OPTIONS);
    expect(result).toEqual({ ok: true, linkText: "yapjoin1:Abc", linkOperationId: LINK_OPERATION_ID });
  });
});

describe("inviteDialogJoinLinkAction", () => {
  it("shows an own dialog-shaped link with a day or more left again", async () => {
    vi.mocked(scopedJoinLinks).mockResolvedValue({ links: [DIALOG_LINK] });
    vi.mocked(scopedJoinLinkText).mockResolvedValue({
      linkText: "yapjoin1:Old",
      linkOperationId: LINK_OPERATION_ID,
    });

    const result = await inviteDialogJoinLinkAction(SPACE_ID, NOW_MS);

    expect(scopedJoinLinkText).toHaveBeenCalledWith(SPACE_ID, LINK_OPERATION_ID);
    expect(scopedCreateJoinLink).not.toHaveBeenCalled();
    expect(result).toEqual({ ok: true, linkText: "yapjoin1:Old" });
  });

  it.each([
    ["another device's", { ...DIALOG_LINK, own: false }],
    ["a used-up or lapsed", { ...DIALOG_LINK, admits: false }],
    ["a limited", { ...DIALOG_LINK, maxUses: 10 }],
    ["an approval", { ...DIALOG_LINK, requiresApproval: true }],
    ["a never-expiring", { ...DIALOG_LINK, expiresAtMs: null }],
    ["a nearly lapsed", { ...DIALOG_LINK, expiresAtMs: NOW_MS + DAY_MS - 1 }],
  ])("makes a new link instead of reusing %s one", async (_label, link) => {
    vi.mocked(scopedJoinLinks).mockResolvedValue({ links: [link] });
    vi.mocked(scopedCreateJoinLink).mockResolvedValue({
      linkText: "yapjoin1:New",
      linkOperationId: "d".repeat(64),
    });

    const result = await inviteDialogJoinLinkAction(SPACE_ID, NOW_MS);

    expect(scopedCreateJoinLink).toHaveBeenCalledWith(SPACE_ID, INVITE_DIALOG_LINK_OPTIONS);
    expect(scopedJoinLinkText).not.toHaveBeenCalled();
    expect(result).toEqual({ ok: true, linkText: "yapjoin1:New" });
  });
});

describe("approveScopedJoinRequestAction", () => {
  it("calls the bridge with the right ids then refetches pending requests", async () => {
    vi.mocked(scopedApproveJoinRequest).mockResolvedValue({ inviteOperationId: "o".repeat(64) });
    vi.mocked(scopedPendingJoinRequests).mockResolvedValue({ requests: [], refusedCount: 0, lastRefusedAtMs: null });
    const store = createScopedSpaceQueryStore();

    const result = await approveScopedJoinRequestAction(store, SPACE_ID, REQUESTER_ACCOUNT_ID);

    expect(scopedApproveJoinRequest).toHaveBeenCalledWith(SPACE_ID, REQUESTER_ACCOUNT_ID);
    expect(scopedPendingJoinRequests).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true });
    const entry = store.getState().entries[scopedJoinRequestsKey(SPACE_ID)];
    expect(entry?.kind).toBe("joinRequests");
  });
});

describe("denyScopedJoinRequestAction", () => {
  it("calls the bridge with the right ids then refetches pending requests", async () => {
    vi.mocked(scopedDenyJoinRequest).mockResolvedValue({ removed: true });
    vi.mocked(scopedPendingJoinRequests).mockResolvedValue({ requests: [], refusedCount: 0, lastRefusedAtMs: null });
    const store = createScopedSpaceQueryStore();

    const result = await denyScopedJoinRequestAction(store, SPACE_ID, REQUESTER_ACCOUNT_ID);

    expect(scopedDenyJoinRequest).toHaveBeenCalledWith(SPACE_ID, REQUESTER_ACCOUNT_ID);
    expect(scopedPendingJoinRequests).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true });
  });

  it("surfaces the bridge's own error code without refetching", async () => {
    vi.mocked(scopedDenyJoinRequest).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    const result = await denyScopedJoinRequestAction(store, SPACE_ID, REQUESTER_ACCOUNT_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_found" });
    expect(scopedPendingJoinRequests).not.toHaveBeenCalled();
  });
});
