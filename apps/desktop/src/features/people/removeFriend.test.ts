import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import { removeFriend, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { endPersonCallsAfter } from "../calls/callImpact";

import { contactMenuItemIds } from "./ContactSection";
import {
  isContactFriend,
  removeFriendErrorMessage,
  removeFriendRequest,
  runRemoveFriend,
} from "./removeFriend";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  removeFriend: vi.fn(),
}));
vi.mock("../calls/callImpact", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../calls/callImpact")>()),
  endPersonCallsAfter: vi.fn(async () => undefined),
}));

const TEXT = enCatalog.people;
const YUKI = "b".repeat(64);

function contact(state: ContactSnapshot["state"]): ContactSnapshot {
  return {
    accountId: YUKI,
    state,
    requestId: state === "pending" ? "request-1" : null,
    profile: { displayName: "Yuki", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
  };
}

beforeEach(() => {
  vi.mocked(removeFriend).mockReset();
  vi.mocked(uiSound).mockClear();
  vi.mocked(endPersonCallsAfter).mockClear();
});

describe("removeFriendRequest", () => {
  it("asks before ending the friendship, saying either side may ask again", async () => {
    const run = vi.fn(async () => ({ ok: true as const }));
    const request = removeFriendRequest(YUKI, "Yuki", TEXT, run, () => true);
    expect(request.title).toBe("Remove Yuki?");
    expect(request.description).toBe(
      "You'll no longer be friends. Either of you can send a new request.",
    );
    expect(request.confirmLabel).toBe("Remove friend");
    expect(request.tone).toBe("danger");
    expect(run).not.toHaveBeenCalled();
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("says the call with the friend ends with the friendship, and nothing when there is none", () => {
    const plain = removeFriendRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }), () => true);
    const inCall = removeFriendRequest(
      YUKI,
      "Yuki",
      TEXT,
      async () => ({ ok: true }),
      () => true,
      ["This also ends your call with Yuki."],
    );
    expect(inCall.description).toBe(`${plain.description} This also ends your call with Yuki.`);
  });

  it("has Turkish words", () => {
    const request = removeFriendRequest(
      YUKI,
      "Yuki",
      trCatalog.people,
      async () => ({ ok: true }),
      () => true,
    );
    expect(request.title).toBe("Yuki arkadaşlıktan çıkarılsın mı?");
    expect(request.description).toBe(
      "İki taraf için de arkadaşlık biter. Sonra yeniden istek gönderebilirsin.",
    );
    expect(request.confirmLabel).toBe("Arkadaşlıktan çıkar");
  });

  it("closes on its own once the person is no friend anymore", () => {
    let still = true;
    const request = removeFriendRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }), () => still);
    still = false;
    expect(request.target?.isCurrent()).toBe(false);
    expect(request.target?.invalidatedMessage).toBe("This person isn't your friend anymore.");
  });
});

describe("runRemoveFriend", () => {
  it("ends the friendship and refreshes the lists from the snapshot it returns", async () => {
    const snapshot = { revision: 9 } as unknown as AppSnapshot;
    vi.mocked(removeFriend).mockResolvedValue(snapshot);
    const onSnapshot = vi.fn();
    await expect(runRemoveFriend(YUKI, onSnapshot, TEXT)).resolves.toEqual({ ok: true });
    expect(removeFriend).toHaveBeenCalledWith(YUKI);
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);
  });

  it("ends the call with the friend once the friendship has ended, not before", async () => {
    vi.mocked(removeFriend).mockImplementation(async () => {
      expect(endPersonCallsAfter).not.toHaveBeenCalled();
      return { revision: 9 } as unknown as AppSnapshot;
    });
    await runRemoveFriend(YUKI, vi.fn(), TEXT);
    // A friendship's end does not touch a stream watched in a Space call.
    expect(endPersonCallsAfter).toHaveBeenCalledWith(YUKI, false);
  });

  it("ends no call when the friendship was not ended", async () => {
    vi.mocked(removeFriend).mockRejectedValue({ code: "contact_not_friend" });
    await runRemoveFriend(YUKI, vi.fn(), TEXT);
    expect(endPersonCallsAfter).not.toHaveBeenCalled();
  });

  it("maps contact_not_friend to its words and refreshes nothing", async () => {
    vi.mocked(removeFriend).mockRejectedValue({ code: "contact_not_friend" });
    const onSnapshot = vi.fn();
    await expect(runRemoveFriend(YUKI, onSnapshot, TEXT)).resolves.toEqual({
      ok: false,
      message: "This person isn't your friend anymore.",
    });
    expect(onSnapshot).not.toHaveBeenCalled();
  });

  it("says block's other refusals in People's own words", () => {
    expect(removeFriendErrorMessage("friend_network_unavailable", TEXT)).toBe("Connection is not ready.");
    expect(removeFriendErrorMessage("backend_unavailable", TEXT)).toContain("Detail code: backend_unavailable");
  });
});

describe("isContactFriend", () => {
  afterEach(() => canonicalStore.setState(canonicalStore.getInitialState(), true));

  it("reads the canonical snapshot's contacts", () => {
    expect(isContactFriend(YUKI)).toBe(false);
    canonicalStore.setState({
      loadState: {
        kind: "ready",
        snapshot: { account: { state: "ready", contacts: [contact("accepted")] } },
      },
    } as unknown as Partial<ReturnType<typeof canonicalStore.getState>>);
    expect(isContactFriend(YUKI)).toBe(true);
    expect(isContactFriend("c".repeat(64))).toBe(false);
  });
});

describe("a People row's menu", () => {
  const all = { removeFriend: true, unblock: true, removeIgnored: false };

  it("offers Remove friend for an accepted contact, before Block", () => {
    expect(contactMenuItemIds(contact("accepted"), all)).toEqual(["remove-friend", "block"]);
  });

  it("offers it to nobody else, and only where the list can run it", () => {
    expect(contactMenuItemIds(contact("pending"), all)).toEqual(["ignore", "block"]);
    expect(contactMenuItemIds(contact("blocked"), all)).toEqual(["unblock"]);
    expect(contactMenuItemIds(contact("accepted"), { removeFriend: false, unblock: true, removeIgnored: false })).toEqual([
      "block",
    ]);
  });

  it("offers Remove for an ignore a restored backup carried, which has no request id (BKP-03)", () => {
    expect(contactMenuItemIds(contact("ignored"), { ...all, removeIgnored: true })).toEqual([
      "block",
      "remove-ignored",
    ]);
  });
});

describe("the interface sound of a removed friend", () => {
  it("is heard as a deletion once the friendship has ended, and not when it is refused", async () => {
    vi.mocked(removeFriend).mockResolvedValue({ revision: 9 } as unknown as AppSnapshot);
    await runRemoveFriend(YUKI, vi.fn(), TEXT);
    expect(vi.mocked(uiSound).mock.calls).toEqual([["deleted"]]);

    vi.mocked(uiSound).mockClear();
    vi.mocked(removeFriend).mockRejectedValue({ code: "contact_not_friend" });
    await runRemoveFriend(YUKI, vi.fn(), TEXT);
    expect(uiSound).not.toHaveBeenCalled();
  });
});
