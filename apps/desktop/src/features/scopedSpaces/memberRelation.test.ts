import { beforeEach, describe, expect, it, vi } from "vitest";

import { blockContact, type AppSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";

import { blockMemberRequest, runBlockMember } from "./memberRelation";

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  blockContact: vi.fn(),
}));

const TEXT = enCatalog.people;
const YUKI = "b".repeat(64);

beforeEach(() => {
  vi.mocked(blockContact).mockReset();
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
