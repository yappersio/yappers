import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { trCatalog } from "../../i18n/catalogs/tr";
import { FRIEND_REQUEST_COALESCE_MS } from "./friendWatcher";
import { createHarness } from "./notificationHarness";
import { ALICE, BOB, contact } from "./notificationFixtures";

const request = (accountId = BOB, displayName = "Bob") =>
  contact({
    accountId,
    state: "pending",
    canAccept: true,
    requestId: "request-in",
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
  });

const sentRequest = (accountId = BOB, displayName = "Bob") =>
  contact({
    accountId,
    state: "pending",
    canAccept: false,
    requestId: "request-out",
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
  });

const friend = (accountId = BOB, displayName = "Bob") =>
  contact({
    accountId,
    state: "accepted",
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
  });

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** Delivers a snapshot, waits out the request window, and lets the engine settle. */
async function accept(
  harness: ReturnType<typeof createHarness>,
  contacts: Parameters<ReturnType<typeof createHarness>["acceptContacts"]>[0],
) {
  harness.acceptContacts(contacts);
  await vi.advanceTimersByTimeAsync(FRIEND_REQUEST_COALESCE_MS);
  await harness.settle();
}

describe("a friend request", () => {
  it("notifies with the person's name and the friend request sound, in a focused window too", async () => {
    const harness = createHarness({ contacts: [friend(ALICE, "Alice")] });
    await harness.start();
    await accept(harness, [friend(ALICE, "Alice"), request()]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
      title: "New friend request",
      body: "Bob wants to be your friend.",
    });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("friendRequest");
  });

  it("does not notify of a request that was waiting when the run started", async () => {
    const harness = createHarness({ contacts: [request()] });
    await harness.start();
    await accept(harness, [request()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("notifies of a request once, however many snapshots follow", async () => {
    const harness = createHarness({ contacts: [friend(ALICE, "Alice")] });
    await harness.start();
    await accept(harness, [friend(ALICE, "Alice"), request()]);
    await accept(harness, [friend(ALICE, "Alice"), request()]);
    await accept(harness, [friend(ALICE, "Alice"), request(), friend("d".repeat(64), "Dora")]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("coalesces several requests in the window into one notice", async () => {
    const harness = createHarness({ contacts: [] });
    await harness.start();
    await accept(harness, [request(BOB, "Bob"), request(ALICE, "Alice")]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
      title: "New friend requests",
      body: "2 people want to be your friends.",
    });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("friendRequest");
  });

  it("still tells requests that arrive beyond the window apart", async () => {
    const harness = createHarness({ contacts: [] });
    await harness.start();
    await accept(harness, [request(BOB, "Bob")]);
    await accept(harness, [request(BOB, "Bob"), request(ALICE, "Alice")]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenNthCalledWith(2, {
      title: "New friend request",
      body: "Alice wants to be your friend.",
    });
  });

  it("is silenced by Do Not Disturb", async () => {
    const harness = createHarness({ contacts: [] });
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    await accept(harness, [request()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("keeps the sound when only the desktop notifications are off", async () => {
    const harness = createHarness({ contacts: [] });
    harness.preferences.getState().update({ desktop: false });
    await harness.start();
    await accept(harness, [request()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("friendRequest");
  });

  it("speaks in the current language", async () => {
    const harness = createHarness({ contacts: [] });
    harness.deps.environment.copy = () => trCatalog.notifications.toast;
    await harness.start();
    await accept(harness, [request()]);
    expect(harness.notifier.show).toHaveBeenCalledWith({
      title: "Yeni arkada\u{15f}l\u{131}k iste\u{11f}i",
      body: "Bob seninle arkada\u{15f} olmak istiyor.",
    });
  });
});

describe("an accepted friend request", () => {
  it("notifies when the person the reader asked accepts", async () => {
    const harness = createHarness({ contacts: [sentRequest()] });
    await harness.start();
    await accept(harness, [friend()]);
    expect(harness.notifier.show).toHaveBeenCalledExactlyOnceWith({
      title: "Friend request accepted",
      body: "Bob accepted your friend request.",
    });
    expect(harness.sounds.play).toHaveBeenCalledExactlyOnceWith("friendRequest");
  });

  it("does not notify of a request the reader accepted, here or on another device", async () => {
    const harness = createHarness({ contacts: [request()] });
    await harness.start();
    await accept(harness, [friend()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    expect(harness.sounds.play).not.toHaveBeenCalled();
  });

  it("is silenced by Do Not Disturb", async () => {
    const harness = createHarness({ contacts: [sentRequest()] });
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    await accept(harness, [friend()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });
});

describe("the friend watcher's run", () => {
  it("stops watching with the engine", async () => {
    const harness = createHarness({ contacts: [] });
    await harness.start();
    harness.engine.stop();
    await accept(harness, [request()]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });
});

it.each(["en", "tr"])("unknown friend OS notices use a localized name in %s", async (locale) => {
  const harness = createHarness({ contacts: [] });
  if (locale === "tr") harness.deps.environment.copy = () => trCatalog.notifications.toast;
  await harness.start();
  await accept(harness, [contact({
    accountId: BOB, state: "pending", canAccept: true,
    requestId: "unknown-name", profile: null,
  })]);
  const notice = harness.notifier.show.mock.calls[0][0];
  expect(notice.body).toContain(harness.deps.environment.copy().unknownActor);
  expect(notice.body).not.toContain(BOB.slice(0, 7));
  harness.engine.stop();
});
