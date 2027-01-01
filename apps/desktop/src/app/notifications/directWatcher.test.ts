import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { trCatalog } from "../../i18n/catalogs/tr";
import type { ConversationMessageSnapshot } from "../../bridge/backend";
import { CATCH_UP_DELAY_MS } from "../../features/messages/catchUpQueue";
import { conversationKey } from "../../features/messages/conversationStore";
import { NOW, conversationScope, createHarness, type Harness } from "./notificationHarness";
import { ALICE, BOB, ME, contact, directMessage } from "./notificationFixtures";
import { CATCH_UP_LAG_MS, createAwayWindows } from "./awayNews";
import { chatLockStore } from "../../features/chatLock/chatLockStore";
import { enCatalog } from "../../i18n/catalogs/en";

/** A message the friend sent that this device admitted after the run started. */
function newMessage(seq: number, text = "hi", overrides: Partial<ConversationMessageSnapshot> = {}) {
  return directMessage({ archiveSeq: String(seq), text, admittedAtMs: NOW + 5, peerAccountId: ALICE, ...overrides });
}

async function arrive(
  harness: Harness,
  messages: ConversationMessageSnapshot[],
  readThroughSeq: string | null = null,
  peer = ALICE,
) {
  harness.world.directPages.set(peer, messages);
  harness.world.directRead.set(peer, readThroughSeq);
  await harness.emit([conversationScope(peer)]);
}

describe("a direct message", () => {
  it("keeps a locked chat's notice content-free while the Locked view is open", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    chatLockStore.getState().applyStatus({
      canLock: true, deviceAuth: true, appPassword: false, entryVisible: true,
      entryUnread: null, codeSet: false, locked: [`dm:${ALICE}`], sessionOpen: true, seq: 10,
    });
    await arrive(harness, [newMessage(5, "MARKER secret")]);
    const shown = harness.notifier.show.mock.calls.at(-1)?.[0];
    expect(shown?.title).not.toBe("Alice");
    expect(shown?.body).toBe(enCatalog.chatLock.noticeOne);
    expect(JSON.stringify(shown)).not.toContain("MARKER");
    chatLockStore.getState().applyStatus({
      canLock: true, deviceAuth: true, appPassword: false, entryVisible: false,
      entryUnread: null, codeSet: false, locked: [], sessionOpen: false, seq: 11,
    });
    harness.engine.stop();
  });

  it("notes quiet away news for a push-hint tap to open (m12)", async () => {
    const awayArrival = vi.fn();
    const harness = createHarness({ awayNews: () => true, awayArrival });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "while closed", { createdAtMs: NOW - 60_000 })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(awayArrival).toHaveBeenCalledExactlyOnceWith({ kind: "direct", peerAccountId: ALICE }, NOW - 60_000);
  });
  it("raises nothing on mobile for a mailbox catch-up, one look per arriving message (m12)", async () => {
    const away = createAwayWindows();
    const harness = createHarness({ awayNews: (created, arrived, started) => away.isAway(created, arrived, started) });
    await harness.start();
    harness.world.focused = false;
    const late = (seq: number) =>
      newMessage(seq, `old ${seq}`, { createdAtMs: NOW + seq, admittedAtMs: NOW + seq + CATCH_UP_LAG_MS + 1_000 });
    await arrive(harness, [late(5)]);
    await arrive(harness, [late(6), late(5)]);
    await arrive(harness, [late(7), late(6), late(5)]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });
  it("stays silent on mobile when it came while the app was away, and still notifies live news (m2)", async () => {
    const harness = createHarness({ awayNews: (atMs) => atMs < NOW + 100 });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "while away", { createdAtMs: NOW + 50 })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
    await arrive(harness, [newMessage(6, "live", { createdAtMs: NOW + 200 }), newMessage(5, "while away", { createdAtMs: NOW + 50 })]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({ title: "Alice", body: "live" });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("direct");
  });

  it("notifies an unfocused window: the sender as the title, the text as the body, the direct sound", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "  are you\nthere? ")]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({ title: "Alice", body: "are you there?" });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("direct");
  });

  it("notifies a focused window that shows something else", async () => {
    const harness = createHarness();
    await harness.start();
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    harness.world.open = { kind: "direct", peerAccountId: BOB };
    await arrive(harness, [newMessage(6), newMessage(5)]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
  });

  it("says nothing while that conversation is open in a focused window", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.open = { kind: "direct", peerAccountId: ALICE };
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("notifies an unfocused window even when that conversation is the open one", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    harness.world.open = { kind: "direct", peerAccountId: ALICE };
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("tells a message once and the next one when it comes", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    await arrive(harness, [newMessage(5, "one")]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    await arrive(harness, [newMessage(6, "two"), newMessage(5, "one")]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenLastCalledWith({ title: "Alice", body: "two" });
  });

  it("never notifies of the reader's own messages, from any device", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "sent from the phone", { direction: "outgoing" })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("does not notify of messages admitted before the run started, or already read", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(4, "from the mailbox at start", { admittedAtMs: NOW - 1 })]);
    await arrive(harness, [newMessage(9, "read on another device")], "9");
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("does not notify of someone who is not a friend", async () => {
    const harness = createHarness({ contacts: [contact({ accountId: ALICE, state: "pending", canAccept: true })] });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5)]);
    expect(harness.refreshConversation).not.toHaveBeenCalled();
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("says only that there is a new message when the content is off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ showContent: false });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "a secret")]);
    expect(harness.notifier.show).toHaveBeenCalledWith({ title: "Alice", body: "New message" });
  });

  it("keeps the sound when only the desktop notifications are off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ desktop: false });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("direct");
  });

  it("is silenced by Do Not Disturb, but the conversation still loads: the unread counts stay right", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "quiet")]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
    expect(harness.refreshConversation).toHaveBeenCalledWith(ME, ALICE);
    const entry = harness.conversations.getState().entries[conversationKey(ME, ALICE)];
    expect(entry?.messages.map((message) => message.text)).toEqual(["quiet"]);
  });

  it("looks at the newest page of a conversation the reader left at an old message", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    // "Show in chat" jumped to an old message, then the reader went elsewhere.
    const key = conversationKey(ME, ALICE);
    const old = newMessage(2, "old", { admittedAtMs: NOW - 1 });
    const store = harness.conversations.getState();
    store.activateAccount(ME);
    const generation = harness.conversations.getState().beginNewest(key, "around");
    expect(generation).not.toBeNull();
    harness.conversations.getState().applyAround(key, generation ?? 0, {
      revision: 1,
      messages: [old],
      nextBeforeSeq: null,
      readThroughSeq: null,
      readThroughCreatedAtMs: null,
      hasNewer: true,
    });
    expect(harness.conversations.getState().entries[key]?.window.mode).toBe("archive");
    await arrive(harness, [newMessage(5, "new"), old]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({ title: "Alice", body: "new" });
  });

  it("tells once, with its sound, of a message that comes while its chat is open at old history, and keeps that place", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    harness.world.open = { kind: "direct", peerAccountId: ALICE };
    const key = conversationKey(ME, ALICE);
    const old = newMessage(2, "old", { admittedAtMs: NOW - 1 });
    harness.world.directPages.set(ALICE, [old]);
    await harness.adapter.open(ME, ALICE);
    const generation = harness.conversations.getState().beginNewest(key, "around")!;
    harness.conversations.getState().applyAround(key, generation, {
      revision: 1, messages: [old], nextBeforeSeq: null, readThroughSeq: null, readThroughCreatedAtMs: null, hasNewer: true,
    });
    const place = () => harness.conversations.getState().entries[key]!.window;
    const before = place();
    expect(before.mode).toBe("archive");

    await arrive(harness, [newMessage(5, "new"), old]);
    await arrive(harness, [newMessage(5, "new"), old]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({ title: "Alice", body: "new" });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("direct");
    expect(place()).toBe(before);

    // Back at the newest messages, nothing is told again; the next one is.
    await harness.adapter.returnToNewest(ME, ALICE);
    await arrive(harness, [newMessage(5, "new"), old]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    await arrive(harness, [newMessage(6, "next"), newMessage(5, "new"), old]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
  });

  it("is not told again after Do Not Disturb ends", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "quiet")]);
    harness.preferences.getState().update({ doNotDisturb: false });
    await arrive(harness, [newMessage(5, "quiet")]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("goes on when a load fails", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    harness.refreshConversation.mockRejectedValueOnce(new Error("no backend"));
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    await arrive(harness, [newMessage(5)]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("names the friend as the contact list does", async () => {
    const harness = createHarness({
      contacts: [
        contact({
          accountId: BOB,
          profile: { displayName: "Bobby", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
        }),
      ],
    });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "yo", { peerAccountId: BOB })], null, BOB);
    expect(harness.notifier.show).toHaveBeenCalledWith({ title: "Bobby", body: "yo" });
  });

  it("delivers nothing once the run has stopped", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    let release: (loaded: boolean) => void = () => undefined;
    harness.refreshConversation.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          release = resolve;
        }),
    );
    harness.world.directPages.set(ALICE, [newMessage(5)]);
    await harness.emit([conversationScope()]);
    harness.engine.stop();
    release(true);
    await harness.settle();
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });
});

describe("a full invalidation", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  /** Lets the window that gathers a run of full notices pass, and the look it starts finish. */
  async function afterTheWindow(harness: Harness) {
    await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS);
    await harness.settle();
  }

  /** A full notice names no conversation: the backend lost track of what changed. */
  async function full(harness: Harness, fullCause: "overflow" | "lag" | "command" = "lag") {
    await harness.emit([], { full: true, fullCause });
    await afterTheWindow(harness);
  }

  it("tells of a message that came in a burst the backend reported as full", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.world.directPages.set(ALICE, [newMessage(6, "two"), newMessage(5, "one")]);
    await full(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenLastCalledWith({ title: "Alice", body: "two" });
  });

  it("does not tell again of what was told or already read", async () => {
    const harness = createHarness({ contacts: [contact({ accountId: ALICE }), contact({ accountId: BOB })] });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "told")]);
    await arrive(harness, [newMessage(4, "old", { peerAccountId: BOB })], null, BOB);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    harness.world.directPages.set(BOB, [newMessage(9, "read elsewhere", { peerAccountId: BOB }), newMessage(4, "old", { peerAccountId: BOB })]);
    harness.world.directRead.set(BOB, "9");
    await full(harness);
    await full(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
  });

  it("looks at the conversations it watches, not at every friend", async () => {
    const harness = createHarness({ contacts: [contact({ accountId: ALICE }), contact({ accountId: BOB })] });
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.refreshConversation.mockClear();
    harness.world.directPages.set(BOB, [newMessage(7, "from a friend not looked at yet", { peerAccountId: BOB })]);
    await full(harness);
    expect(harness.refreshConversation.mock.calls.map(([, peer]) => peer)).toEqual([ALICE]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("also looks at a conversation the reader opened, which the watcher never saw an event of", async () => {
    const bobby = { displayName: "Bobby", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 };
    const harness = createHarness({ contacts: [contact({ accountId: ALICE }), contact({ accountId: BOB, profile: bobby })] });
    await harness.start();
    harness.world.focused = false;
    harness.world.directPages.set(BOB, []);
    await harness.refreshConversation(ME, BOB);
    harness.world.directPages.set(BOB, [newMessage(7, "while away", { peerAccountId: BOB })]);
    await full(harness);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({ title: "Bobby", body: "while away" });
  });

  it("ignores a friend who is no longer one", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.acceptContacts([contact({ accountId: ALICE, state: "blocked" })]);
    harness.refreshConversation.mockClear();
    harness.world.directPages.set(ALICE, [newMessage(6, "two"), newMessage(5, "one")]);
    await full(harness);
    expect(harness.refreshConversation).not.toHaveBeenCalled();
  });

  it("looks at nothing after a command's full notice, which cannot bring in a message", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.refreshConversation.mockClear();
    harness.world.directPages.set(ALICE, [newMessage(6, "two"), newMessage(5, "one")]);
    await full(harness, "command");
    expect(harness.refreshConversation).not.toHaveBeenCalled();
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("looks at them after an overflow as after a lag", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.world.directPages.set(ALICE, [newMessage(6, "two"), newMessage(5, "one")]);
    await full(harness, "overflow");
    expect(harness.notifier.show).toHaveBeenLastCalledWith({ title: "Alice", body: "two" });
  });

  it("looks only once, after the window, for a run of full notices", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.refreshConversation.mockClear();
    for (let step = 0; step < 5; step++) {
      await harness.emit([], { full: true, fullCause: step % 2 === 0 ? "lag" : "overflow" });
      await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS / 10);
    }
    expect(harness.refreshConversation).not.toHaveBeenCalled();
    await afterTheWindow(harness);
    expect(harness.refreshConversation).toHaveBeenCalledTimes(1);
  });

  it("looks at nothing once the run has stopped before the window passed", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await arrive(harness, [newMessage(5, "one")]);
    harness.refreshConversation.mockClear();
    await harness.emit([], { full: true });
    harness.engine.stop();
    await afterTheWindow(harness);
    expect(harness.refreshConversation).not.toHaveBeenCalled();
  });

  describe("with many conversations", () => {
    const FRIENDS = Array.from({ length: 6 }, (_, index) => String(index + 5).repeat(64));

    /** Every friend watched, the later ones with the newer last message; reads then stay open. */
    async function watchAll() {
      const harness = createHarness({ contacts: FRIENDS.map((accountId) => contact({ accountId })) });
      await harness.start();
      harness.world.focused = false;
      for (const [index, peer] of FRIENDS.entries()) {
        await arrive(harness, [newMessage(10, "first", { peerAccountId: peer, createdAtMs: NOW + index })], null, peer);
      }
      const started: string[] = [];
      const open = new Map<string, () => void>();
      let active = 0;
      let peak = 0;
      const bridge = harness.refreshConversation.getMockImplementation()!;
      harness.refreshConversation.mockImplementation((accountId, peer) => {
        started.push(peer);
        peak = Math.max(peak, ++active);
        return new Promise<boolean>((resolve) => {
          open.set(peer, () => {
            --active;
            void bridge(accountId, peer).then(resolve);
          });
        });
      });
      return { harness, started, open, peak: () => peak };
    }

    it("looks at them two at a time, the one with the newest message first", async () => {
      const { harness, started, open, peak } = await watchAll();
      await harness.emit([], { full: true });
      await afterTheWindow(harness);
      expect(started).toEqual([FRIENDS[5], FRIENDS[4]]);
      for (let step = 0; step < FRIENDS.length; step++) {
        open.get(started[step])!();
        await harness.settle();
      }
      expect(started).toEqual([...FRIENDS].reverse());
      expect(peak()).toBe(2);
    });

    it("looks at one once when it is asked for twice, and not at all after the run stopped", async () => {
      const { harness, started, open } = await watchAll();
      await harness.emit([], { full: true });
      await harness.emit([], { full: true });
      await afterTheWindow(harness);
      expect(started).toHaveLength(2);
      harness.engine.stop();
      for (const peer of [...started]) open.get(peer)!();
      await harness.settle();
      expect(started).toHaveLength(2);
    });
  });
});

it.each(["en", "tr"])("unknown direct OS senders use a localized name in %s", async (locale) => {
  const harness = createHarness({ contacts: [contact({ accountId: ALICE, profile: null })] });
  if (locale === "tr") harness.deps.environment.copy = () => trCatalog.notifications.toast;
  await harness.start();
  harness.world.focused = false;
  await arrive(harness, [newMessage(5)]);
  expect(harness.notifier.show.mock.calls[0][0].title)
    .toBe(harness.deps.environment.copy().unknownActor);
  harness.engine.stop();
});
