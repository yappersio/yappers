import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinGuard,
  scopedJoinLinks,
  scopedJoinLinkText,
  scopedJoinPolicy,
  scopedPendingJoinRequests,
  scopedRedeemJoinLink,
  scopedRevokeJoinLink,
  scopedSetJoinPolicy,
} from "./scopedJoinBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const REQUESTER_ACCOUNT_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const INVITE_OPERATION_ID = "4".repeat(64);
const LINK_OPERATION_ID = "6".repeat(64);
const JOIN_LINK = `yapjoin1:${"B".repeat(40)}`;
const LINK_OPTIONS = { expiresInMs: 3_600_000, maxUses: 10, requiresApproval: true };
const LINK_SUMMARY = {
  linkOperationId: LINK_OPERATION_ID,
  creatorAccountId: REQUESTER_ACCOUNT_ID,
  createdAtMs: 1_737_000_000_000,
  expiresAtMs: null,
  maxUses: 10,
  uses: 3,
  requiresApproval: false,
  admits: true,
  own: true,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedJoinPolicy/scopedSetJoinPolicy", () => {
  it.each(["invite_only", "approval", "open"] as const)(
    "scopedJoinPolicy accepts policy %s",
    async (policy) => {
      vi.mocked(invoke).mockResolvedValue({ policy });
      const response = await scopedJoinPolicy(SPACE_ID);
      expect(invoke).toHaveBeenCalledWith("scoped_join_policy", { spaceId: SPACE_ID });
      expect(response).toEqual({ policy });
    },
  );

  it("scopedJoinPolicy rejects an unrecognised policy string", async () => {
    vi.mocked(invoke).mockResolvedValue({ policy: "public" });
    await expect(scopedJoinPolicy(SPACE_ID)).rejects.toThrow();
  });

  it("scopedSetJoinPolicy passes the policy through and returns the operation response", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedSetJoinPolicy(SPACE_ID, "approval");
    expect(invoke).toHaveBeenCalledWith("scoped_set_join_policy", {
      spaceId: SPACE_ID,
      policy: "approval",
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });
});

describe("scopedCreateJoinLink/scopedJoinLinkText", () => {
  it("passes the options through and returns the parsed link", async () => {
    vi.mocked(invoke).mockResolvedValue({ linkText: JOIN_LINK, linkOperationId: LINK_OPERATION_ID });
    const response = await scopedCreateJoinLink(SPACE_ID, LINK_OPTIONS);
    expect(invoke).toHaveBeenCalledWith("scoped_create_join_link", {
      spaceId: SPACE_ID,
      ...LINK_OPTIONS,
    });
    expect(response).toEqual({ linkText: JOIN_LINK, linkOperationId: LINK_OPERATION_ID });
  });

  it("rejects a response carrying an invite link's prefix instead", async () => {
    vi.mocked(invoke).mockResolvedValue({
      linkText: `yapinvite1:${"B".repeat(40)}`,
      linkOperationId: LINK_OPERATION_ID,
    });
    await expect(scopedCreateJoinLink(SPACE_ID, LINK_OPTIONS)).rejects.toThrow();
  });

  it("reads an existing link's text by its id", async () => {
    vi.mocked(invoke).mockResolvedValue({ linkText: JOIN_LINK, linkOperationId: LINK_OPERATION_ID });
    await scopedJoinLinkText(SPACE_ID, LINK_OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_join_link_text", {
      spaceId: SPACE_ID,
      linkOperationId: LINK_OPERATION_ID,
    });
  });

  it("rejects a response without the link's id", async () => {
    vi.mocked(invoke).mockResolvedValue({ linkText: JOIN_LINK });
    await expect(scopedJoinLinkText(SPACE_ID, LINK_OPERATION_ID)).rejects.toThrow();
  });
});

describe("scopedJoinGuard", () => {
  it("returns the work asked and the surge", async () => {
    const guard = { workBits: 9, surgeUntilMs: 1_737_000_000_000, recentJoins: 12 };
    vi.mocked(invoke).mockResolvedValue(guard);
    const response = await scopedJoinGuard(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_join_guard", { spaceId: SPACE_ID });
    expect(response).toEqual(guard);
  });

  it("rejects a guard with a missing surge", async () => {
    vi.mocked(invoke).mockResolvedValue({ workBits: 8, recentJoins: 0 });
    await expect(scopedJoinGuard(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedJoinLinks/scopedRevokeJoinLink", () => {
  it("returns the parsed links", async () => {
    vi.mocked(invoke).mockResolvedValue({ links: [LINK_SUMMARY] });
    const response = await scopedJoinLinks(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_join_links", { spaceId: SPACE_ID });
    expect(response).toEqual({ links: [LINK_SUMMARY] });
  });

  it.each([
    ["extra key", { ...LINK_SUMMARY, extra: true }],
    ["use limit past u16", { ...LINK_SUMMARY, maxUses: 70_000 }],
    ["string expiry", { ...LINK_SUMMARY, expiresAtMs: "soon" }],
    ["missing own", { ...LINK_SUMMARY, own: undefined }],
  ])("rejects a link with %s", async (_label, link) => {
    vi.mocked(invoke).mockResolvedValue({ links: [link] });
    await expect(scopedJoinLinks(SPACE_ID)).rejects.toThrow();
  });

  it("revokes by the link's id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedRevokeJoinLink(SPACE_ID, LINK_OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_revoke_join_link", {
      spaceId: SPACE_ID,
      linkOperationId: LINK_OPERATION_ID,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });
});

describe("scopedRedeemJoinLink", () => {
  it("pre-validates the link text before invoking", async () => {
    await expect(scopedRedeemJoinLink("not-a-link", null, null)).rejects.toThrow("linkText is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes displayName and note through and returns a joined outcome", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    const response = await scopedRedeemJoinLink(JOIN_LINK, "Alex", "Hi there");
    expect(invoke).toHaveBeenCalledWith("scoped_redeem_join_link", {
      linkText: JOIN_LINK,
      displayName: "Alex",
      note: "Hi there",
    });
    expect(response).toEqual({ outcome: "joined", spaceId: SPACE_ID });
  });

  it("returns a requestPending outcome with a null displayName and note", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    const response = await scopedRedeemJoinLink(JOIN_LINK, null, null);
    expect(invoke).toHaveBeenCalledWith("scoped_redeem_join_link", {
      linkText: JOIN_LINK,
      displayName: null,
      note: null,
    });
    expect(response).toEqual({ outcome: "requestPending", spaceId: SPACE_ID });
  });

  it("rejects an unrecognised outcome tag", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "rejected", spaceId: SPACE_ID });
    await expect(scopedRedeemJoinLink(JOIN_LINK, null, null)).rejects.toThrow();
  });
});

describe("scopedPendingJoinRequests", () => {
  it("returns requests with and without a display name and note", async () => {
    const withName = {
      requesterAccountId: REQUESTER_ACCOUNT_ID,
      linkOperationId: LINK_OPERATION_ID,
      displayName: "Alex",
      note: "Ada sent me",
      requestedAtMs: 1_737_000_000_000,
    };
    const withoutName = {
      requesterAccountId: "5".repeat(64),
      linkOperationId: null,
      displayName: null,
      note: null,
      requestedAtMs: 1_737_000_000_001,
    };
    vi.mocked(invoke).mockResolvedValue({
      requests: [withName, withoutName],
      refusedCount: 3,
      lastRefusedAtMs: 1_737_000_000_002,
    });
    const response = await scopedPendingJoinRequests(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_pending_join_requests", { spaceId: SPACE_ID });
    expect(response).toEqual({
      requests: [withName, withoutName],
      refusedCount: 3,
      lastRefusedAtMs: 1_737_000_000_002,
    });
  });

  it("accepts an empty-string display name (the backend never normalises it to null)", async () => {
    vi.mocked(invoke).mockResolvedValue({
      requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: null, displayName: "", note: null, requestedAtMs: 1 }],
      refusedCount: 0,
      lastRefusedAtMs: null,
    });
    await expect(scopedPendingJoinRequests(SPACE_ID)).resolves.toBeTruthy();
  });

  it.each([
    ["extra request key", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: null, displayName: null, note: null, requestedAtMs: 1, extra: true }], refusedCount: 0, lastRefusedAtMs: null }],
    ["missing note", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: null, displayName: null, requestedAtMs: 1 }], refusedCount: 0, lastRefusedAtMs: null }],
    ["non-string note", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: null, displayName: null, note: 7, requestedAtMs: 1 }], refusedCount: 0, lastRefusedAtMs: null }],
    ["bad linkOperationId", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: "short", displayName: null, note: null, requestedAtMs: 1 }], refusedCount: 0, lastRefusedAtMs: null }],
    ["bad requesterAccountId", { requests: [{ requesterAccountId: "short", linkOperationId: null, displayName: null, note: null, requestedAtMs: 1 }], refusedCount: 0, lastRefusedAtMs: null }],
    ["negative requestedAtMs", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, linkOperationId: null, displayName: null, note: null, requestedAtMs: -1 }], refusedCount: 0, lastRefusedAtMs: null }],
    ["missing refusedCount", { requests: [], lastRefusedAtMs: null }],
    ["negative refusedCount", { requests: [], refusedCount: -1, lastRefusedAtMs: null }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedPendingJoinRequests(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedApproveJoinRequest/scopedDenyJoinRequest", () => {
  it("scopedApproveJoinRequest returns the authored invite operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ inviteOperationId: INVITE_OPERATION_ID });
    const response = await scopedApproveJoinRequest(SPACE_ID, REQUESTER_ACCOUNT_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_approve_join_request", {
      spaceId: SPACE_ID,
      requesterAccountId: REQUESTER_ACCOUNT_ID,
    });
    expect(response).toEqual({ inviteOperationId: INVITE_OPERATION_ID });
  });

  it("scopedDenyJoinRequest is idempotent: an unknown requester returns removed: false", async () => {
    vi.mocked(invoke).mockResolvedValue({ removed: false });
    const response = await scopedDenyJoinRequest(SPACE_ID, REQUESTER_ACCOUNT_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_deny_join_request", {
      spaceId: SPACE_ID,
      requesterAccountId: REQUESTER_ACCOUNT_ID,
    });
    expect(response).toEqual({ removed: false });
  });
});
