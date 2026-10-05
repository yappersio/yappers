import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinPolicy,
  scopedPendingJoinRequests,
  scopedRedeemJoinLink,
  scopedSetJoinPolicy,
} from "./scopedJoinBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const REQUESTER_ACCOUNT_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const INVITE_OPERATION_ID = "4".repeat(64);
const JOIN_LINK = `hubjoin1:${"B".repeat(40)}`;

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

describe("scopedCreateJoinLink", () => {
  it("returns the parsed link text", async () => {
    vi.mocked(invoke).mockResolvedValue({ linkText: JOIN_LINK });
    const response = await scopedCreateJoinLink(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_create_join_link", { spaceId: SPACE_ID });
    expect(response).toEqual({ linkText: JOIN_LINK });
  });

  it("rejects a response carrying an invite link's prefix instead", async () => {
    vi.mocked(invoke).mockResolvedValue({ linkText: `hubinvite1:${"B".repeat(40)}` });
    await expect(scopedCreateJoinLink(SPACE_ID)).rejects.toThrow();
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
      displayName: "Alex",
      note: "Ada sent me",
      requestedAtMs: 1_737_000_000_000,
    };
    const withoutName = {
      requesterAccountId: "5".repeat(64),
      displayName: null,
      note: null,
      requestedAtMs: 1_737_000_000_001,
    };
    vi.mocked(invoke).mockResolvedValue({ requests: [withName, withoutName] });
    const response = await scopedPendingJoinRequests(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_pending_join_requests", { spaceId: SPACE_ID });
    expect(response).toEqual({ requests: [withName, withoutName] });
  });

  it("accepts an empty-string display name (the backend never normalises it to null)", async () => {
    vi.mocked(invoke).mockResolvedValue({
      requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, displayName: "", note: null, requestedAtMs: 1 }],
    });
    await expect(scopedPendingJoinRequests(SPACE_ID)).resolves.toBeTruthy();
  });

  it.each([
    ["extra request key", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, displayName: null, note: null, requestedAtMs: 1, extra: true }] }],
    ["missing note", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, displayName: null, requestedAtMs: 1 }] }],
    ["non-string note", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, displayName: null, note: 7, requestedAtMs: 1 }] }],
    ["bad requesterAccountId", { requests: [{ requesterAccountId: "short", displayName: null, note: null, requestedAtMs: 1 }] }],
    ["negative requestedAtMs", { requests: [{ requesterAccountId: REQUESTER_ACCOUNT_ID, displayName: null, note: null, requestedAtMs: -1 }] }],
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
