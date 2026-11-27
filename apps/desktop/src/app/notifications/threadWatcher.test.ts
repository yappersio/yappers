import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import { setShownThread } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { NOW, channelScope, createHarness, type Harness } from "./notificationHarness";
import { ALICE, ME, GENERAL, SPACE } from "./notificationFixtures";
import { encodeNoticeTarget, parseNoticeTarget } from "./noticeTarget";
import { risenFollowedThreads } from "./threadWatcher";

const ANCHOR = "9".repeat(64);

function thread(overrides: Partial<ScopedThreadSummary> = {}): ScopedThreadSummary {
  return {
    threadId: "8".repeat(64),
    anchor: ANCHOR,
    channelId: GENERAL,
    creatorAccountId: ALICE,
    createdAtMs: NOW - 60_000,
    title: "Trip plans",
    archived: false,
    locked: false,
    hidden: false,
    hiddenForMe: false,
    following: true,
    autoArchive: "24h",
    tags: [],
    standalone: false,
    replyCount: 0,
    lastActivityMs: NOW - 60_000,
    lastMessage: null,
    unread: 0,
    canManage: false,
    ...overrides,
  };
}

const withLast = (overrides: Partial<ScopedThreadSummary> = {}) =>
  thread({
    unread: 1,
    replyCount: 1,
    lastMessage: { createOperationId: "7".repeat(64), authorAccountId: ALICE, createdAtMs: NOW - 2_000, preview: "day one is booked" },
    ...overrides,
  });

describe("risenFollowedThreads", () => {
  const rows = (...threads: ScopedThreadSummary[]) => [{ channelId: GENERAL, threads }];

  it("only learns the counts on the first look of a Space", () => {
    const { risen, counts } = risenFollowedThreads(new Map(), rows(thread({ unread: 4 })), true);
    expect(risen).toEqual([]);
    expect(counts.get(ANCHOR)).toBe(4);
  });

  it("names a followed thread whose unread count rose", () => {
    const { risen } = risenFollowedThreads(new Map([[ANCHOR, 1]]), rows(thread({ unread: 2 })), false);
    expect(risen.map((entry) => entry.anchor)).toEqual([ANCHOR]);
  });

  it("names nothing for a count that stayed or fell, or for a thread the reader does not follow", () => {
    expect(risenFollowedThreads(new Map([[ANCHOR, 2]]), rows(thread({ unread: 2 })), false).risen).toEqual([]);
    expect(risenFollowedThreads(new Map([[ANCHOR, 2]]), rows(thread({ unread: 0 })), false).risen).toEqual([]);
    expect(risenFollowedThreads(new Map(), rows(thread({ unread: 3, following: false })), false).risen).toEqual([]);
  });

  it("leaves out archived, hidden and hidden-for-me threads", () => {
    for (const hidden of [{ archived: true }, { hidden: true }, { hiddenForMe: true }]) {
      expect(risenFollowedThreads(new Map(), rows(thread({ unread: 3, ...hidden })), false).risen).toEqual([]);
    }
  });
});

describe("a notification target that names a thread", () => {
  it("keeps the thread through the desktop's round trip, and still reads a channel's", () => {
    const target = { kind: "channel", spaceId: SPACE, channelId: GENERAL, thread: ANCHOR } as const;
    expect(parseNoticeTarget(encodeNoticeTarget(target))).toEqual(target);
    expect(parseNoticeTarget(encodeNoticeTarget({ kind: "channel", spaceId: SPACE, channelId: GENERAL }))).toEqual({
      kind: "channel", spaceId: SPACE, channelId: GENERAL,
    });
    expect(parseNoticeTarget(JSON.stringify({ ...target, thread: "bad id!" }))).toBeNull();
  });
});

describe("the thread watcher", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    setShownThread(null);
  });

  async function started(): Promise<Harness> {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = false;
    harness.fetchSidebarThreads.mockResolvedValue([{ channelId: GENERAL, threads: [thread()], more: 0 }]);
    // The first look only learns the counts.
    await harness.emit([channelScope()]);
    await harness.settle();
    await vi.advanceTimersByTimeAsync(1_500);
    return harness;
  }

  async function arrives(harness: Harness, summary: ScopedThreadSummary = withLast()) {
    harness.fetchSidebarThreads.mockResolvedValue([{ channelId: GENERAL, threads: [summary], more: 0 }]);
    harness.fetchChannelThreads.mockResolvedValue([summary]);
    await harness.emit([channelScope()]);
    await harness.settle();
    await vi.advanceTimersByTimeAsync(1_500);
    await harness.settle();
  }

  it("tells of a new message in a followed thread, and a click opens the thread", async () => {
    const harness = await started();
    harness.notifier.show.mockClear();
    await arrives(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    const shown = harness.notifier.show.mock.calls[0][0];
    expect(shown.title).toContain("Trip plans");
    expect(shown.body).toContain("day one is booked");
    expect(harness.targets.at(-1)).toEqual({ kind: "channel", spaceId: SPACE, channelId: GENERAL, thread: ANCHOR });
    harness.engine.stop();
  });

  it("stays silent for a thread the reader does not follow", async () => {
    const harness = await started();
    harness.notifier.show.mockClear();
    await arrives(harness, withLast({ following: false }));
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.engine.stop();
  });

  it("stays silent while the window looks at that thread", async () => {
    const harness = await started();
    harness.world.focused = true;
    setShownThread({ spaceId: SPACE, channelId: GENERAL, anchor: ANCHOR });
    harness.notifier.show.mockClear();
    await arrives(harness);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.engine.stop();
  });

  it("does not tell of the reader's own message", async () => {
    const harness = await started();
    harness.notifier.show.mockClear();
    const own = withLast();
    await arrives(harness, { ...own, lastMessage: { ...own.lastMessage!, authorAccountId: ME } });
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.engine.stop();
  });
});
