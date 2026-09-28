import { beforeEach, describe, expect, it, vi } from "vitest";

import { blockContact, type AppSnapshot, type FriendControlResponse } from "../../bridge/backend";
import { requestFriendFromSpace } from "../../bridge/shortCodesBridge";
import { enCatalog } from "../../i18n/catalogs/en";

import { blockMemberRequest, runBlockMember, runMemberFriendRequest } from "./memberRelation";

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  blockContact: vi.fn(),
}));
vi.mock("../../bridge/shortCodesBridge", () => ({
  requestFriendFromSpace: vi.fn(),
}));

const TEXT = enCatalog.people;
const YUKI = "b".repeat(64);
const SPACE_ID = "c".repeat(64);

beforeEach(() => {
  vi.mocked(blockContact).mockReset();
  vi.mocked(requestFriendFromSpace).mockReset();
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

  it("says a refusal in People's words", async () => {
    vi.mocked(blockContact).mockRejectedValue({ code: "friend_network_unavailable" });
    await expect(runBlockMember(YUKI, vi.fn(), TEXT)).resolves.toEqual({
      ok: false,
      message: "Connection is not ready.",
    });
  });

  it("says a full contact list plainly, and keeps the generic words for any other failure", async () => {
    vi.mocked(blockContact).mockRejectedValue({ code: "contact_capacity" });
    await expect(runBlockMember(YUKI, vi.fn(), TEXT)).resolves.toEqual({
      ok: false,
      message: "Your contact list is full, so no one else can be blocked.",
    });
    vi.mocked(blockContact).mockRejectedValue({ code: "friend_decision_failed" });
    await expect(runBlockMember(YUKI, vi.fn(), TEXT)).resolves.toEqual({
      ok: false,
      message: "Action could not be completed.",
    });
  });

  it("never promises the other side is told", () => {
    const request = blockMemberRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }));
    expect(request.description).toContain("They aren't told.");
    expect(enCatalog.people.error("contact_capacity")).not.toBe(enCatalog.people.error("unknown"));
  });
});

describe("Add friend from the member list (plan slice FF1)", () => {
  it("sends the request straight away, through the member's friend code, and refreshes from the snapshot", async () => {
    const snapshot = { revision: 4 } as unknown as AppSnapshot;
    vi.mocked(requestFriendFromSpace).mockResolvedValue({ snapshot } as FriendControlResponse);
    const onSnapshot = vi.fn();
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", onSnapshot)).resolves.toBeNull();
    expect(requestFriendFromSpace).toHaveBeenCalledWith(SPACE_ID, YUKI, "Ayla");
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);
  });

  it("returns a refusal's code, said in People's words", async () => {
    vi.mocked(requestFriendFromSpace).mockRejectedValue({ code: "member_friend_code_unavailable" });
    const errorCode = await runMemberFriendRequest(SPACE_ID, YUKI, "Ayla", vi.fn());
    expect(errorCode).toBe("member_friend_code_unavailable");
    expect(TEXT.error(errorCode ?? "")).toBe("They don't share a friend code yet. Ask them for their code.");
  });

  it("asks for a profile first instead of sending without the reader's name", async () => {
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, null, vi.fn())).resolves.toBe(
      "profile_required_for_friend_request",
    );
    await expect(runMemberFriendRequest(SPACE_ID, YUKI, "  ", vi.fn())).resolves.toBe(
      "profile_required_for_friend_request",
    );
    expect(requestFriendFromSpace).not.toHaveBeenCalled();
  });
});
