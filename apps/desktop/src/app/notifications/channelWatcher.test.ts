import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { CATCH_UP_DELAY_MS } from "../../features/messages/catchUpQueue";
import { NOW, channelScope, createHarness, type Harness } from "./notificationHarness";
import { GENERAL, RANDOM, SPACE, channelSummary, scopedMessage } from "./notificationFixtures";
import { chatLockStore } from "../../features/chatLock/chatLockStore";
import { enCatalog } from "../../i18n/catalogs/en";

const KEY = (channelId = GENERAL) => `${SPACE}/${channelId}`;

function fresh(overrides: Parameters<typeof scopedMessage>[0] = {}): ScopedMessage {
  return scopedMessage({ createdAtMs: NOW - 2_000, ...overrides });
}

/** The channel's newest page, newest first, and the event that names the channel. */
async function arrive(harness: Harness, page: ScopedMessage[], channelId = GENERAL) {
  harness.world.pages.set(KEY(channelId), page);
  await harness.emit([channelScope(channelId)]);
}

describe("a locked group", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("keeps its notice content-free while the Locked view is open", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    chatLockStore.getState().applyStatus({
      canLock: true, deviceAuth: true, appPassword: false, entryVisible: true,
      entryUnread: null, codeSet: false, locked: [`group:${SPACE}`], sessionOpen: true, seq: 20,
    });
    await arrive(harness, [fresh({ text: "MARKER secret" })]);
    const shown = harness.notifier.show.mock.calls.at(-1)?.[0];
    expect(shown?.title).not.toContain("Atlas");
    expect(shown?.body).toBe(enCatalog.chatLock.noticeOne);
    expect(JSON.stringify(shown)).not.toContain("MARKER");
    chatLockStore.getState().applyStatus({
      canLock: true, deviceAuth: true, appPassword: false, entryVisible: false,
      entryUnread: null, codeSet: false, locked: [], sessionOpen: false, seq: 21,
    });
    harness.engine.stop();
  });
});

describe("a full invalidation", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  /** Lets the window that gathers a run of full notices pass, and the looks it starts finish. */
  async function afterTheWindow(harness: Harness) {
    await vi.advanceTimersByTimeAsync(Math.max(CATCH_UP_DELAY_MS, 500) + 500);
    await harness.settle();
  }

  /** A full notice names no channel: the backend lost track of what changed. */
  async function full(harness: Harness, fullCause: "overflow" | "lag" | "command" = "lag") {
    await harness.emit([], { full: true, fullCause });
    await afterTheWindow(harness);
  }

  async function watching() {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    return harness;
  }

  it("tells of a channel message that came in a burst the backend reported as full", async () => {
    const harness = await watching();
    const first = fresh({ text: "one" });
    await arrive(harness, [first]);
    harness.world.pages.set(KEY(), [fresh({ text: "two" }), first]);
    await full(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    expect(harness.notifier.show).toHaveBeenLastCalledWith({
      title: "Atlas \u{203a} #general",
      body: "Alice: two",
    });
  });

  it("looks at it after an overflow as after a lag, and tells nothing twice", async () => {
    const harness = await watching();
    const first = fresh({ text: "one" });
    await arrive(harness, [first]);
    harness.world.pages.set(KEY(), [fresh({ text: "two" }), first]);
    await full(harness, "overflow");
    await full(harness, "lag");
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
  });

  it("looks only at channels it has already looked at", async () => {
    const harness = await watching();
    await arrive(harness, [fresh({ text: "one" })]);
    harness.fetchChannelMessages.mockClear();
    harness.world.pages.set(KEY(RANDOM), [fresh({ text: "in a channel not looked at yet" })]);
    await full(harness);
    expect(harness.fetchChannelMessages.mock.calls).toEqual([[SPACE, GENERAL]]);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("looks at nothing after a command's full notice, which cannot bring in a message", async () => {
    const harness = await watching();
    const first = fresh({ text: "one" });
    await arrive(harness, [first]);
    harness.fetchChannelMessages.mockClear();
    harness.world.pages.set(KEY(), [fresh({ text: "two" }), first]);
    await full(harness, "command");
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
  });

  it("looks only once, after the window, for a run of full notices", async () => {
    const harness = await watching();
    await arrive(harness, [fresh({ text: "one" })]);
    harness.fetchChannelMessages.mockClear();
    for (let step = 0; step < 5; step++) {
      await harness.emit([], { full: true });
      await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS / 10);
    }
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    await afterTheWindow(harness);
    expect(harness.fetchChannelMessages).toHaveBeenCalledTimes(1);
  });

  it("looks at nothing once the run has stopped before the window passed", async () => {
    const harness = await watching();
    await arrive(harness, [fresh({ text: "one" })]);
    harness.fetchChannelMessages.mockClear();
    await harness.emit([], { full: true });
    harness.engine.stop();
    await afterTheWindow(harness);
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
  });

  describe("with many channels", () => {
    const CHANNELS = Array.from({ length: 6 }, (_, index) => String(index + 6).repeat(64));

    /** Every channel looked at, in order; reads then stay open until answered. */
    async function watchAll() {
      const harness = createHarness({
        channels: CHANNELS.map((channelId) => channelSummary({ channelId, name: `c${channelId[0]}` })),
      });
      await harness.start();
      harness.world.focused = false;
      for (const channelId of CHANNELS) await arrive(harness, [fresh({ text: "first" })], channelId);
      const started: string[] = [];
      const open = new Map<string, () => void>();
      let active = 0;
      let peak = 0;
      const original = harness.fetchChannelMessages.getMockImplementation()!;
      harness.fetchChannelMessages.mockImplementation((spaceId, channelId) => {
        started.push(channelId);
        peak = Math.max(peak, ++active);
        return new Promise<ScopedMessage[]>((resolve) => {
          open.set(channelId, () => {
            --active;
            void original(spaceId, channelId).then(resolve);
          });
        });
      });
      return { harness, started, open, peak: () => peak };
    }

    it("looks at them two at a time, the one looked at most recently first", async () => {
      const { harness, started, open, peak } = await watchAll();
      await harness.emit([], { full: true });
      await vi.advanceTimersByTimeAsync(CATCH_UP_DELAY_MS + 500);
      await harness.settle();
      expect(started).toEqual([CHANNELS[5], CHANNELS[4]]);
      for (let step = 0; step < CHANNELS.length; step++) {
        open.get(started[step])!();
        await harness.settle();
      }
      expect(started).toEqual([...CHANNELS].reverse());
      expect(peak()).toBe(2);
    });
  });
});
