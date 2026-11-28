import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { trCatalog } from "../../i18n/catalogs/tr";
import { scopedMembersKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { TOAST_LIMIT, TOAST_WINDOW_MS } from "./notificationEngine";
import { notificationLevelsStore } from "./notificationLevels";
import { NOW, LOCAL_NAME, channelScope, createHarness, type Harness } from "./notificationHarness";
import {
  ALICE,
  BOB,
  GENERAL,
  ME,
  RANDOM,
  SPACE,
  VOICE,
  channelSummary,
  contact,
  scopedMessage,
  spaceSummary,
} from "./notificationFixtures";

/** A channel the cached list does not have yet. */
const NEW_CHANNEL = "6".repeat(64);
const KEY = (channelId = GENERAL, spaceId = SPACE) => `${spaceId}/${channelId}`;

function fresh(overrides: Parameters<typeof scopedMessage>[0] = {}): ScopedMessage {
  return scopedMessage({ createdAtMs: NOW - 2_000, ...overrides });
}

/** The channel's newest page, newest first, and the event that names the channel. */
async function arrive(harness: Harness, page: ScopedMessage[], channelId = GENERAL, spaceId = SPACE) {
  harness.world.pages.set(KEY(channelId, spaceId), page);
  await harness.emit([channelScope(channelId, spaceId)]);
}

function unfocused(harness: Harness) {
  harness.world.focused = false;
}

describe("a message in a Space channel", () => {
  it("notifies an unfocused window: the Space and channel, the sender and the text, and the look's sound", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: "lunch at noon?" })]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: lunch at noon?",
    });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("message");
  });

  it("notifies a focused window that is looking at another channel", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: RANDOM };
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.sounds.play).toHaveBeenCalledWith("message");
  });

  it("says nothing while the channel is open in a focused window", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("says nothing of it later either: a message the reader saw arrive is not news when the window blurs", async () => {
    const harness = createHarness();
    await harness.start();
    const message = fresh();
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
    await arrive(harness, [message]);
    unfocused(harness);
    await arrive(harness, [message]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("notifies an unfocused window even when the channel is the open one", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("tells a message once and the next one when it comes", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    const first = fresh({ text: "one" });
    await arrive(harness, [first]);
    await arrive(harness, [first]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    const second = fresh({ text: "two" });
    await arrive(harness, [second, first]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenLastCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: two",
    });
  });

  it("tells the newest of several new messages", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    const first = fresh({ text: "one" });
    await arrive(harness, [first]);
    await arrive(harness, [fresh({ text: "four" }), fresh({ text: "three" }), fresh({ text: "two" }), first]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenLastCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: four",
    });
    expect(harness.sounds.play).toHaveBeenCalledTimes(2);
  });

  it("never notifies of the reader's own messages, from this device or another", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ authorAccountId: ME, authorDeviceId: "device-me" })]);
    await arrive(harness, [fresh({ authorAccountId: ME, authorDeviceId: "phone" })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("never notifies of a blocked author", async () => {
    const harness = createHarness({
      contacts: [contact({ accountId: ALICE }), contact({ accountId: BOB, state: "blocked" })],
    });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ authorAccountId: BOB })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("gives a mention its own sound, and tells the mentioning message", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    const first = fresh({ text: "warm up" });
    await arrive(harness, [first]);
    await arrive(harness, [fresh({ text: "and one more" }), fresh({ text: `hey @${LOCAL_NAME}, look` }), first]);
    expect(harness.sounds.play).toHaveBeenLastCalledWith("mention");
    expect(harness.notifier.show).toHaveBeenLastCalledWith({
      title: "Atlas \u{203a} #general",
      body: `Alice mentioned you: hey @${LOCAL_NAME}, look`,
    });
  });

  it("counts a reply to the reader's own message as a mention (test round 1, T20)", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    const first = fresh({ text: "warm up" });
    await arrive(harness, [first]);
    const reply = fresh({
      text: "agreed",
      replyTo: {
        targetOperationId: "7".repeat(64),
        state: "available",
        authorAccountId: ME,
        authorDisplayName: LOCAL_NAME,
        excerpt: "my plan",
        hasAttachments: false,
        mentionsReader: true,
      },
    });
    await arrive(harness, [reply, first]);
    expect(harness.sounds.play).toHaveBeenLastCalledWith("mention");
    expect(harness.notifier.show).toHaveBeenLastCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice mentioned you: agreed",
    });
  });

  it("notifies of a mention in the open channel while the window is unfocused, and only then", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
    const first = fresh({ text: "warm up" });
    await arrive(harness, [first]);
    await arrive(harness, [fresh({ text: `@${LOCAL_NAME} ping` }), first]);
    expect(harness.sounds.play).not.toHaveBeenCalled();
    unfocused(harness);
    await arrive(harness, [fresh({ text: `@${LOCAL_NAME} ping again` }), first]);
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("mention");
  });

  it("finds a mention by the name signed for the Space too", async () => {
    const harness = createHarness();
    harness.queryStore.getState().replace(scopedMembersKey(SPACE), {
      kind: "members",
      spaceId: SPACE,
      status: "ready",
      members: [
        {
          accountId: ME,
          isOwner: false,
          isLocal: true,
          displayName: "Skipper",
          membershipOperationId: "0".repeat(64),
          isAdmin: false,
          roleIds: [],
          hasAvatar: false,
          photoHash: null,
          profileRevision: null,
          automated: false,
        },
      ],
      requestGeneration: 99,
      errorCode: null,
    });
    await harness.start();
    unfocused(harness);
    const first = fresh();
    await arrive(harness, [first]);
    await arrive(harness, [fresh({ text: "ahoy @skipper" }), first]);
    expect(harness.sounds.play).toHaveBeenLastCalledWith("mention");
  });

  it("reads a role mention at the mentions level only when the flag names the channel", async () => {
    notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
    try {
      const harness = createHarness();
      await harness.start();
      unfocused(harness);
      const role = fresh({ text: "for @Moderators", roleMention: true });
      harness.world.pages.set(KEY(), [role]);
      await harness.emit([channelScope()]);
      expect(harness.notifier.show).not.toHaveBeenCalled();
      await harness.emit([channelScope(undefined, undefined, true)]);
      expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
        title: "Atlas \u{203a} #general",
        body: "Alice mentioned you: for @Moderators",
      });
      expect(harness.sounds.play).toHaveBeenLastCalledWith("mention");
    } finally {
      notificationLevelsStore.setState({ levels: {}, totals: {} });
    }
  });

  it("names the sender from the Space's member list when they are not a friend", async () => {
    const harness = createHarness();
    harness.queryStore.getState().replace(scopedMembersKey(SPACE), {
      kind: "members",
      spaceId: SPACE,
      status: "ready",
      members: [
        {
          accountId: BOB,
          isOwner: false,
          isLocal: false,
          displayName: "Bobby",
          membershipOperationId: "1".repeat(64),
          isAdmin: false,
          roleIds: [],
          hasAvatar: false,
          photoHash: null,
          profileRevision: null,
          automated: false,
        },
      ],
      requestGeneration: 98,
      errorCode: null,
    });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ authorAccountId: BOB, text: "yo" })]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Bobby: yo",
    });
  });

  it("shows only the text when it knows no name for the sender", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ authorAccountId: BOB, text: "who am I" })]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "who am I",
    });
  });

  it("says only that there is a new message when the content is off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ showContent: false });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: "a secret" })]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "New message",
    });
  });

  it("uses the attachments' names for a message without text", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [
      fresh({
        content: {
          kind: "available",
          text: null,
          attachments: [
            {
              originOperationId: "0".repeat(64),
              fileName: "plan.pdf",
              mediaType: "application/pdf",
              ciphertextBytes: 10,
              plaintextBytes: 8,
              state: "available",
            },
          ],
        },
      }),
    ]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: plan.pdf",
    });
  });

  it("speaks in the current language", async () => {
    const harness = createHarness();
    harness.deps.environment.copy = () => trCatalog.notifications.toast;
    harness.preferences.getState().update({ showContent: false });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Yeni mesaj",
    });
  });

  it("titles with the channel alone while the Space's name is not known", async () => {
    const harness = createHarness();
    harness.queryStore.getState().remove("spaceList");
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: "hi" })]);
    expect(harness.notifier.show).toHaveBeenCalledWith({ title: "#general", body: "Alice: hi" });
  });
});

describe("what silences a Space channel", () => {
  it("is Do Not Disturb: nothing is shown, played or even read", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: `@${LOCAL_NAME}` })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
  });

  it("is a muted Space", async () => {
    const harness = createHarness();
    harness.preferences.getState().setSpaceMuted(SPACE, true);
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
  });

  it("is a muted channel, and only that channel", async () => {
    const harness = createHarness();
    harness.preferences.getState().setChannelMuted(SPACE, GENERAL, true);
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    await arrive(harness, [fresh()], RANDOM);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #random",
      body: "Alice: hello",
    });
  });

  it("is not lasting: after the mute ends, the next message notifies", async () => {
    const harness = createHarness();
    harness.preferences.getState().setChannelMuted(SPACE, GENERAL, true);
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: "while muted" })]);
    harness.preferences.getState().setChannelMuted(SPACE, GENERAL, false);
    await arrive(harness, [fresh({ text: "after" }), fresh({ text: "while muted" })]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: after",
    });
  });

  it("is having the desktop notifications and the sounds both off: the channel is not read", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ desktop: false, sounds: false });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("leaves the sound when only the desktop notifications are off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ desktop: false });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("message");
  });

  it("leaves the notification when only the sounds are off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ sounds: false });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });
});

describe("what the Space channel watcher leaves alone", () => {
  it("does not read a voice channel for messages", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await harness.emit([channelScope(VOICE)]);
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("does not notify of a Space the account left or that was deleted", async () => {
    const harness = createHarness({ spaces: [spaceSummary({ archived: true, updateRequired: false })] });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.setSpaces([spaceSummary({ isMember: false })]);
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("does not notify of a message that is not news: old, deleted or its content still on its way", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [scopedMessage({ createdAtMs: NOW - 3_600_000 })]);
    await arrive(harness, [fresh({ content: { kind: "deleted" } })]);
    await arrive(harness, [fresh({ content: { kind: "keyPending" } })]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("ignores an event with no channel in it", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await harness.emit([{ kind: "account" }, { kind: "spaceList" }, { kind: "space", spaceId: SPACE }]);
    await harness.emit([], { full: true });
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
  });

  it("ignores an event of another account, and hears one that names no account", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    harness.world.pages.set(KEY(), [fresh()]);
    await harness.emit([channelScope()], { accountId: "9".repeat(64) });
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    await harness.emit([channelScope()], { accountId: null });
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("reads a channel that is not in the cached list yet, once", async () => {
    const harness = createHarness();
    harness.refreshChannels.mockImplementation(async () => {
      harness.setChannels(SPACE, [
        channelSummary({ channelId: GENERAL, name: "general" }),
        channelSummary({ channelId: NEW_CHANNEL, name: "fresh-channel" }),
      ]);
    });
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh({ text: "welcome" })], NEW_CHANNEL);
    expect(harness.refreshChannels).toHaveBeenCalledExactlyOnceWith(SPACE);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Atlas \u{203a} #fresh-channel",
      body: "Alice: welcome",
    });
  });

  it("gives up on a channel the refreshed list still does not have", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    await arrive(harness, [fresh()], "9".repeat(64));
    expect(harness.refreshChannels).toHaveBeenCalledTimes(1);
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
  });

  it("survives a read that fails, and tries the channel again on the next event", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    harness.fetchChannelMessages.mockRejectedValueOnce(new Error("no backend"));
    await arrive(harness, [fresh()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    await arrive(harness, [fresh({ text: "back" })]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });
});

describe("a run", () => {
  it("ends with stop: it no longer listens, and what was in flight delivers nothing", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    let release: (page: ScopedMessage[]) => void = () => undefined;
    harness.fetchChannelMessages.mockImplementationOnce(
      () =>
        new Promise<ScopedMessage[]>((resolve) => {
          release = resolve;
        }),
    );
    await harness.emit([channelScope()]);
    harness.engine.stop();
    expect(harness.unlisten).toHaveBeenCalledTimes(1);
    release([fresh()]);
    await harness.settle();
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("gives up a listener that arrives after stop", async () => {
    const harness = createHarness();
    let resolve: (stop: () => void) => void = () => undefined;
    harness.deps.listen = () =>
      new Promise((done) => {
        resolve = done;
      });
    harness.engine.start(ME);
    harness.engine.stop();
    resolve(harness.unlisten);
    await harness.settle();
    expect(harness.unlisten).toHaveBeenCalledTimes(1);
  });

  it("is replaced by the next run: only the newest account's events count", async () => {
    const harness = createHarness();
    await harness.start();
    await harness.start("8".repeat(64));
    expect(harness.unlisten).toHaveBeenCalledTimes(1);
    unfocused(harness);
    harness.world.pages.set(KEY(), [fresh()]);
    await harness.emit([channelScope()], { accountId: ME });
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("survives a listener that cannot be set up (the preview, the tests)", async () => {
    const harness = createHarness();
    harness.deps.listen = () => Promise.reject(new Error("no event channel"));
    harness.engine.start(ME);
    await harness.settle();
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("limits system notifications in a flood, not the sounds", async () => {
    const channels = Array.from({ length: TOAST_LIMIT + 3 }, (_, index) =>
      channelSummary({ channelId: `${"d".repeat(63)}${index.toString(16)}`, name: `c${index + 1}` }),
    );
    const harness = createHarness({ channels });
    await harness.start();
    unfocused(harness);
    for (const channel of channels) await arrive(harness, [fresh()], channel.channelId);
    expect(harness.notifier.show).toHaveBeenCalledTimes(TOAST_LIMIT);
    expect(harness.sounds.play).toHaveBeenCalledTimes(channels.length);
    harness.world.now += TOAST_WINDOW_MS;
    await arrive(harness, [fresh({ createdAtMs: harness.world.now - 1_000 })], channels[0].channelId);
    expect(harness.notifier.show).toHaveBeenCalledTimes(TOAST_LIMIT + 1);
  });
});

describe("a locked app (test round 1, T30)", () => {
  it("notifies of news with no content: no Space, channel, sender or text", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.locked = true;
    // The lock screen hides the open channel of a focused window.
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
    await arrive(harness, [fresh({ text: "the launch code is 4471" })]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
      title: "Yappers",
      body: "You have new activity. Unlock Yappers to see it.",
    });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("message");
  });

  it("follows the lock at delivery, and tells the content again once unlocked", async () => {
    const harness = createHarness();
    await harness.start();
    unfocused(harness);
    harness.world.locked = true;
    const first = fresh({ text: "first" });
    await arrive(harness, [first]);
    harness.world.locked = false;
    await arrive(harness, [fresh({ text: "second" }), first]);
    expect(harness.notifier.show.mock.calls).toEqual([
      [{ title: "Yappers", body: "You have new activity. Unlock Yappers to see it." }],
      [{ title: "Atlas \u{203a} #general", body: "Alice: second" }],
    ]);
  });
});
