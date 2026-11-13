import { beforeEach, describe, expect, it, vi } from "vitest";

import { blockContact, type AppSnapshot, type FriendControlResponse } from "../../bridge/backend";
import { requestFriendFromSpace } from "../../bridge/shortCodesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { endPersonCallsAfter } from "../calls/callImpact";

import { blockMemberRequest, runBlockMember, runMemberFriendRequest } from "./memberRelation";

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  blockContact: vi.fn(),
}));
vi.mock("../../bridge/shortCodesBridge", () => ({
  requestFriendFromSpace: vi.fn(),
}));
vi.mock("../calls/callImpact", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../calls/callImpact")>()),
  endPersonCallsAfter: vi.fn(async () => undefined),
}));

const TEXT = enCatalog.people;
const YUKI = "b".repeat(64);
const SPACE_ID = "c".repeat(64);

function control(deliveryPath: FriendControlResponse["deliveryPath"]): FriendControlResponse {
  return {
    snapshot: { revision: 4 } as unknown as AppSnapshot,
    requestId: "1", deliveryId: null, packetId: null, deliveryPath,
    receiptVerified: deliveryPath === "direct_receipt",
    outboxPending: deliveryPath === "deferred" || deliveryPath === "direct_only",
    localFriendInvitePrepared: true, deliveryStateDegraded: false, networkRefreshFailed: false,
  };
}

beforeEach(() => {
  vi.mocked(blockContact).mockReset();
  vi.mocked(requestFriendFromSpace).mockReset();
  vi.mocked(endPersonCallsAfter).mockClear();
});

describe("blocking a Space member", () => {
  it("asks first, naming the person and what a block does", async () => {
    const run = vi.fn(async () => ({ ok: true as const }));
    const request = blockMemberRequest(YUKI, "Yuki", TEXT, run);
    expect(request.title).toBe("Block Yuki?");
    expect(request.tone).toBe("danger");
    expect(request.confirmLabel).toBe("Block");
    expect(run).not.toHaveBeenCalled();
    await request.action?.(new AbortController().signal);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("blocks by account id, whether or not the member is a contact, and refreshes from the snapshot", async () => {
    const snapshot = { revision: 3 } as unknown as AppSnapshot;
    vi.mocked(blockContact).mockResolvedValue(snapshot);
    const onSnapshot = vi.fn();
    await expect(runBlockMember(YUKI, onSnapshot, TEXT)).resolves.toEqual({ ok: true });
    expect(blockContact).toHaveBeenCalledWith(YUKI);
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);
  });

  it("says the call and the stream that end with the block, and nothing when there are none", () => {
    const plain = blockMemberRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }));
    const inCall = blockMemberRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }), [
      "This also ends your call with Yuki.",
      "This also stops the stream you are watching from Yuki.",
    ]);
    expect(plain.description).toBe(TEXT.blockMemberDetail);
    expect(inCall.description).toBe(
      `${TEXT.blockMemberDetail} This also ends your call with Yuki.` +
        " This also stops the stream you are watching from Yuki.",
    );
  });

  it("ends the calls with the member, including a stream they share, once the block went through", async () => {
    vi.mocked(blockContact).mockImplementation(async () => {
      expect(endPersonCallsAfter).not.toHaveBeenCalled();
      return { revision: 3 } as unknown as AppSnapshot;
    });
    await runBlockMember(YUKI, vi.fn(), TEXT);
    expect(endPersonCallsAfter).toHaveBeenCalledWith(YUKI, true);
  });

  it("ends no call when the block was refused", async () => {
    vi.mocked(blockContact).mockRejectedValue({ code: "friend_decision_failed" });
    await runBlockMember(YUKI, vi.fn(), TEXT);
    expect(endPersonCallsAfter).not.toHaveBeenCalled();
  });

  it("says a refusal in People's words", async () => {
    vi.mocked(blockContact).mockRejectedValue({ code: "friend_network_unavailable" });
    await expect(runBlockMember(YUKI, vi.fn(), TEXT)).resolves.toEqual({
      ok: false,
      message: "Connection is not ready.",
    });
  });

  it("keeps the generic words for any other failure", async () => {
    vi.mocked(blockContact).mockRejectedValue({ code: "friend_decision_failed" });
    await expect(runBlockMember(YUKI, vi.fn(), TEXT)).resolves.toEqual({
      ok: false,
      message: TEXT.error("friend_decision_failed"),
    });
  });

  it("never promises the other side is told", () => {
    const request = blockMemberRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }));
    expect(request.description).toContain("They aren't told.");
  });
});

describe("Add friend from the member list (plan slice FF1)", () => {
  it("sends the request straight away, through the member's friend code, and refreshes from the snapshot", async () => {
    vi.mocked(requestFriendFromSpace).mockResolvedValue(control("direct_receipt"));
    const onSnapshot = vi.fn();
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", onSnapshot)).resolves.toEqual({
      errorCode: null, notice: null,
    });
    expect(requestFriendFromSpace).toHaveBeenCalledWith(SPACE_ID, YUKI, "Ayla");
    expect(onSnapshot).toHaveBeenCalledWith({ revision: 4 });
  });

  it("says queued for direct_only and deferred, and retry later for retry_later", async () => {
    for (const path of ["direct_only", "deferred"] as const) {
      vi.mocked(requestFriendFromSpace).mockResolvedValue(control(path));
      await expect(runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", vi.fn())).resolves.toEqual({
        errorCode: null, notice: "queued",
      });
    }
    vi.mocked(requestFriendFromSpace).mockResolvedValue(control("retry_later"));
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", vi.fn())).resolves.toEqual({
      errorCode: null, notice: "retry_later",
    });
  });

  it("returns a refusal's code, said in People's words", async () => {
    vi.mocked(requestFriendFromSpace).mockRejectedValue({ code: "member_friend_code_unavailable" });
    const result = await runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", vi.fn());
    expect(result).toEqual({ errorCode: "member_friend_code_unavailable", notice: null });
    expect(TEXT.error(result.errorCode ?? "")).toBe(
      "Their invite can't be used. Ask them for their friend code.");
  });

  it("asks for a profile first instead of sending without the reader's name", async () => {
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, null, vi.fn())).resolves.toEqual({
      errorCode: "profile_required_for_friend_request", notice: null,
    });
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, "  ", vi.fn())).resolves.toEqual({
      errorCode: "profile_required_for_friend_request", notice: null,
    });
    expect(requestFriendFromSpace).not.toHaveBeenCalled();
  });
});
