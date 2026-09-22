import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedPendingJoinRequests,
  scopedSetJoinPolicy,
} from "../../bridge/scopedJoinBridge";

import {
  approveScopedJoinRequestAction,
  createScopedJoinLinkAction,
  denyScopedJoinRequestAction,
  setScopedJoinPolicyAction,
} from "./scopedSpaceSettingsActions";
import { scopedJoinRequestsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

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
const REQUESTER_ACCOUNT_ID = "b".repeat(64);

beforeEach(() => {
  vi.mocked(scopedSetJoinPolicy).mockReset();
  vi.mocked(scopedCreateJoinLink).mockReset();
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
  it("calls the bridge with the Space id and returns the link text", async () => {
    vi.mocked(scopedCreateJoinLink).mockResolvedValue({ linkText: "hubjoin1:Abc" });

    const result = await createScopedJoinLinkAction(SPACE_ID);

    expect(scopedCreateJoinLink).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true, linkText: "hubjoin1:Abc" });
  });
});

describe("approveScopedJoinRequestAction", () => {
  it("calls the bridge with the right ids then refetches pending requests", async () => {
    vi.mocked(scopedApproveJoinRequest).mockResolvedValue({ inviteOperationId: "o".repeat(64) });
    vi.mocked(scopedPendingJoinRequests).mockResolvedValue({ requests: [] });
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
    vi.mocked(scopedPendingJoinRequests).mockResolvedValue({ requests: [] });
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
