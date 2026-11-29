import { describe, expect, it, vi } from "vitest";

import type { SystemNotificationRequest } from "../../bridge/notificationBridge";
import { parseNoticeTarget } from "./noticeTarget";
import { FRIEND_REQUEST_COALESCE_MS } from "./friendWatcher";import { readNoticeTargetFacts } from "./noticeTargetFacts";
import { createNotificationEngine } from "./notificationEngine";
import {
  NOW,
  channelScope,
  conversationScope,
  createHarness,
  type Harness,
} from "./notificationHarness";
import {
  ALICE,
  BOB,
  GENERAL,
  ME,
  RANDOM,
  SPACE,
  contact,
  directMessage,
  scopedMessage,
} from "./notificationFixtures";
import { openNoticeTarget } from "./openNoticeTarget";
import { createOsNotifier } from "./osNotifier";

const friend = (accountId: string, displayName: string) =>
  contact({
    accountId,
    state: "accepted",
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
  });

const request = (accountId: string, displayName: string) =>
  contact({
    accountId,
    state: "pending",
    canAccept: true,
    requestId: "request-in",
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
  });

async function channelMessage(harness: Harness, channelId = GENERAL, text = "hello") {
  harness.world.pages.set(`${SPACE}/${channelId}`, [
    scopedMessage({ createdAtMs: NOW - 2_000, text }),
  ]);
  await harness.emit([channelScope(channelId)]);
}

async function directArrives(harness: Harness, peer = ALICE) {
  harness.world.directPages.set(peer, [
    directMessage({ archiveSeq: "5", admittedAtMs: NOW + 5, peerAccountId: peer }),
  ]);
  await harness.emit([conversationScope(peer)]);
}

describe("the conversation a notification names", () => {
  it("is the channel of a Space message, beside its words", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await channelMessage(harness, RANDOM);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
      title: "Atlas \u{203a} #random",
      body: "Alice: hello",
    });
    expect(harness.targets).toEqual([{ kind: "channel", spaceId: SPACE, channelId: RANDOM }]);
  });

  it("is the friend of a direct message", async () => {
    const harness = createHarness({ contacts: [friend(ALICE, "Alice"), friend(BOB, "Bob")] });
    await harness.start();
    harness.world.focused = false;
    await directArrives(harness, BOB);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.targets).toEqual([{ kind: "direct", peerAccountId: BOB }]);
  });

  it("is the person of a friend request", async () => {
    const harness = createHarness({ contacts: [friend(ALICE, "Alice")] });
    await harness.start();
    harness.acceptContacts([friend(ALICE, "Alice"), request(BOB, "Bob")]);
    await new Promise((resolve) => setTimeout(resolve, FRIEND_REQUEST_COALESCE_MS + 50));
    await harness.settle();
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.targets).toEqual([{ kind: "person", accountId: BOB }]);
  });

  it("is the person who accepted the reader's friend request", async () => {
    const harness = createHarness({
      contacts: [contact({ accountId: BOB, state: "pending", canAccept: false })],
    });
    await harness.start();
    harness.acceptContacts([friend(BOB, "Bob")]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.targets).toEqual([{ kind: "person", accountId: BOB }]);
  });

  it("is none for the notice of a locked app: it names no Space, channel or person", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.locked = true;
    await channelMessage(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.targets).toEqual([undefined]);
    expect(JSON.stringify(harness.notifier.show.mock.calls)).not.toContain(SPACE);
  });

  it("is kept for each notice, in the order they were shown", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    await channelMessage(harness, GENERAL, "one");
    await directArrives(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.targets).toEqual([
      { kind: "channel", spaceId: SPACE, channelId: GENERAL },
      { kind: "direct", peerAccountId: ALICE },
    ]);
  });

  it("is none when nothing was shown", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ desktop: false });
    await harness.start();
    harness.world.focused = false;
    await channelMessage(harness);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.targets).toEqual([]);
  });
});

/** The engine on the real notifier, sending to a list instead of the desktop. */
async function withSystemNotifier() {
  const harness = createHarness({ contacts: [friend(ALICE, "Alice")] });
  const sent: SystemNotificationRequest[] = [];
  const notifier = createOsNotifier(() => ({ noticeOne: "New message", noticeMany: "{count} new messages" }), {
    isPermissionGranted: () => Promise.resolve(true),
    requestPermission: () => Promise.resolve("granted"),
    sendNotification: (request) => {
      sent.push(request);
      return Promise.resolve();
    },
  });
  const engine = createNotificationEngine({ ...harness.deps, notifier });
  engine.start(ME);
  await harness.settle();
  harness.world.focused = false;

  const actions = {
    openChannel: vi.fn(),
    openDirect: vi.fn(),
    openFriend: vi.fn(),
    openPeople: vi.fn(),
    unavailable: vi.fn(),
  };
  /** What a click on the newest notification does, as the desktop would hand it back. */
  function click(locked = false) {
    const target = parseNoticeTarget(sent.at(-1)?.target);
    expect(target).not.toBeNull();
    const facts = readNoticeTargetFacts(
      { canonical: harness.canonical, queryStore: harness.queryStore },
      ME,
      locked,
    );
    return openNoticeTarget(target!, facts, actions);
  }
  return { harness, sent, actions, click, stop: () => engine.stop() };
}

describe("a click on the notification the desktop showed", () => {
  it("opens the channel of the message", async () => {
    const { harness, sent, actions, click, stop } = await withSystemNotifier();
    await channelMessage(harness, RANDOM);
    await harness.settle();
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ title: "Atlas \u{203a} #random", body: "Alice: hello" });
    expect(click()).toBe("opened");
    expect(actions.openChannel).toHaveBeenCalledExactlyOnceWith(SPACE, RANDOM);
    stop();
  });

  it("opens the conversation with the friend", async () => {
    const { harness, sent, actions, click, stop } = await withSystemNotifier();
    await directArrives(harness);
    await harness.settle();
    expect(sent).toHaveLength(1);
    expect(click()).toBe("opened");
    expect(actions.openDirect).toHaveBeenCalledExactlyOnceWith(ALICE);
    stop();
  });

  it("opens the People page for the person who asked to be a friend", async () => {
    const { harness, sent, actions, click, stop } = await withSystemNotifier();
    harness.acceptContacts([friend(ALICE, "Alice"), request(BOB, "Bob")]);
    await new Promise((resolve) => setTimeout(resolve, FRIEND_REQUEST_COALESCE_MS + 50));
    await harness.settle();
    expect(sent).toHaveLength(1);
    expect(click()).toBe("opened");
    expect(actions.openPeople).toHaveBeenCalledTimes(1);
    expect(actions.openFriend).not.toHaveBeenCalled();
    stop();
  });

  it("opens the profile of the person once they are a friend", async () => {
    const { harness, sent, actions, click, stop } = await withSystemNotifier();
    harness.acceptContacts([friend(ALICE, "Alice"), request(BOB, "Bob")]);
    await new Promise((resolve) => setTimeout(resolve, FRIEND_REQUEST_COALESCE_MS + 50));
    await harness.settle();
    harness.acceptContacts([friend(ALICE, "Alice"), friend(BOB, "Bob")]);
    expect(sent).toHaveLength(1);
    expect(click()).toBe("opened");
    expect(actions.openFriend).toHaveBeenCalledExactlyOnceWith(BOB);
    stop();
  });

  it("says the friend is gone when they were removed after the notification", async () => {
    const { harness, actions, click, stop } = await withSystemNotifier();
    await directArrives(harness);
    await harness.settle();
    harness.acceptContacts([]);
    expect(click()).toBe("gone");
    expect(actions.unavailable).toHaveBeenCalledTimes(1);
    expect(actions.openDirect).not.toHaveBeenCalled();
    stop();
  });

  it("opens nothing once the app locked after the notification", async () => {
    const { harness, actions, click, stop } = await withSystemNotifier();
    await channelMessage(harness);
    await harness.settle();
    expect(click(true)).toBe("held");
    expect(actions.openChannel).not.toHaveBeenCalled();
    stop();
  });

  it("carries no target for a notification shown while the app was locked", async () => {
    const { harness, sent, stop } = await withSystemNotifier();
    harness.world.locked = true;
    await channelMessage(harness);
    await harness.settle();
    expect(sent).toHaveLength(1);
    expect(sent[0]).toEqual({
      title: "Yappers",
      body: "You have new activity. Unlock Yappers to see it.",
      target: null,
      copy: { noticeOne: "New message", noticeMany: "{count} new messages", appLocked: "You have new activity. Unlock Yappers to see it." },
    });
    stop();
  });
});
