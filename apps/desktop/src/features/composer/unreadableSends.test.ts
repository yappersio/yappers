// G0 finding 4: kept rows this version cannot read never block new messages unnoticed. A send refused
// because the waiting messages are full says so when such rows hold the space, and offers to discard
// them; nothing else does, and nothing discards them unasked.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { toast } from "../../shared/ui/overlay/toast";
import { loadedCatalog } from "../../i18n/catalogs/loadCatalog";

import { offerUnreadableSendsRecovery, unreadableSends } from "./unreadableSends";

vi.mock("../../shared/ui/overlay/toast", () => ({ toast: { show: vi.fn(() => "offer"), dismiss: vi.fn() } }));
const discards = vi.hoisted(() => ({ discard: vi.fn(async (_requestId: string) => true) }));
vi.mock("../../bridge/pendingSendsBridge", () => ({ discardPendingSend: discards.discard }));

const copy = {
  title: (count: number) => `${count} unreadable`,
  description: "description",
  discard: "Discard them",
  discarded: "Space freed",
  discardFailed: "Failed",
};

beforeEach(() => {
  vi.mocked(toast.show).mockClear();
  vi.mocked(toast.dismiss).mockClear();
  discards.discard.mockClear();
  unreadableSends.setState({ requestIds: [], discarding: false });
});

describe("the offer to discard unreadable kept sends", () => {
  it("is made when a full device's waiting messages include rows this version cannot read", async () => {
    unreadableSends.setState({ requestIds: ["r1", "r2"], discarding: false });
    offerUnreadableSendsRecovery("pending_sends_full", copy);
    expect(toast.show).toHaveBeenCalledTimes(1);
    const offer = vi.mocked(toast.show).mock.calls[0]![0];
    expect(offer).toMatchObject({ tone: "warning", title: "2 unreadable", duration: "persistent" });
    expect(discards.discard).not.toHaveBeenCalled();
    offer.action!.onAction();
    await vi.waitFor(() => expect(toast.show).toHaveBeenCalledTimes(2));
    expect(toast.dismiss).toHaveBeenCalledWith("offer");
    expect(discards.discard.mock.calls.map(([requestId]) => requestId)).toEqual(["r1", "r2"]);
    expect(vi.mocked(toast.show).mock.calls[1]![0]).toMatchObject({ tone: "positive", title: "Space freed" });
    expect(unreadableSends.getState().requestIds).toEqual([]);
  });

  it.each([
    ["another refusal", "pending_send_storage_failed", ["r1"]],
    ["a full device whose waiting messages all read", "pending_sends_full", []],
  ])("is not made for %s", (_label, code, requestIds) => {
    unreadableSends.setState({ requestIds, discarding: false });
    offerUnreadableSendsRecovery(code, copy);
    expect(toast.show).not.toHaveBeenCalled();
  });

  it("has words in every locale", () => {
    for (const locale of ["en", "tr", "de", "es", "fr", "pt-BR"] as const) {
      const words = loadedCatalog(locale)!.composer.unreadableSends;
      expect(words.title(3)).toContain("3");
      for (const text of [words.description, words.discard, words.discarded, words.discardFailed]) expect(text.length).toBeGreaterThan(0);
    }
  });
});
