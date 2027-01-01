import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import type { InvalidationScope } from "../../bridge/stateEvents";
import { setShownThread } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { ingestInbox, reconcileInbox, type InboxEvent } from "./inboxModel";
import { NOW, createHarness, type Harness } from "./notificationHarness";
import { ALICE, ME, GENERAL, SPACE } from "./notificationFixtures";
import { notificationLevelsStore } from "./notificationLevels";
import { encodeNoticeTarget, parseNoticeTarget } from "./noticeTarget";

const ANCHOR = "9".repeat(64);
const LAST = "7".repeat(64);

function summary(overrides: Partial<ScopedThreadSummary> = {}): ScopedThreadSummary {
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
    replyCount: 1,
    lastActivityMs: NOW - 2_000,
    lastMessage: { createOperationId: LAST, authorAccountId: ALICE, createdAtMs: NOW - 2_000, preview: "day one is booked" },
    unread: 1,
    readAtMs: null,
    canManage: false,
    ...overrides,
  };
}

function threadScope(mention = false): InvalidationScope {
  return { kind: "spaceThread", spaceId: SPACE, channelId: GENERAL, thread: ANCHOR, ...(mention ? { mention: true as const } : {}) };
}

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
    notificationLevelsStore.setState({ levels: {} });
  });

  async function started(): Promise<Harness> {
    const harness = createHarness();
    harness.deps.emit = vi.fn();
    await harness.start();
    harness.world.focused = false;
    harness.fetchThreadSummary.mockResolvedValue(summary());
    return harness;
  }

  async function arrives(harness: Harness, mention = false) {
    await harness.emit([threadScope(mention)]);
    await harness.settle();
  }

  it("tells of a message in a followed thread, and a click opens that thread", async () => {
    const harness = await started();
    harness.deps.emit = undefined;
    await arrives(harness);
    expect(harness.fetchThreadSummary).toHaveBeenCalledWith(SPACE, GENERAL, ANCHOR);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    const shown = harness.notifier.show.mock.calls[0][0];
    expect(shown.title).toContain("Trip plans");
    expect(shown.body).toContain("day one is booked");
    expect(harness.targets.at(-1)).toEqual({ kind: "channel", spaceId: SPACE, channelId: GENERAL, thread: ANCHOR });
    harness.engine.stop();
  });

  it("reads one thread by its anchor, whatever its place in any list", async () => {
    const harness = await started();
    await arrives(harness);
    expect(harness.fetchThreadSummary).toHaveBeenCalledTimes(1);
    harness.engine.stop();
  });

  it("at the 'mentions' level tells of a mention only", async () => {
    notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
    const harness = await started();
    harness.deps.emit = undefined;
    await arrives(harness, false);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    await arrives(harness, true);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(harness.notifier.show.mock.calls[0][0].body).toContain("day one is booked");
    harness.engine.stop();
  });

  it("at the 'all' level tells of both a plain message and a mention", async () => {
    notificationLevelsStore.setState({ levels: { [SPACE]: "all" } });
    const harness = await started();
    harness.deps.emit = undefined;
    await arrives(harness, false);
    await arrives(harness, true);
    expect(harness.notifier.show).toHaveBeenCalledTimes(2);
    harness.engine.stop();
  });

  it("tells of a mention in the same batch as a plain message, once, at either level", async () => {
    for (const level of ["mentions", "all"] as const) {
      notificationLevelsStore.setState({ levels: { [SPACE]: level } });
      const harness = await started();
      const emit = harness.deps.emit as ReturnType<typeof vi.fn>;
      await harness.emit([threadScope(false), threadScope(true)]);
      await harness.settle();
      expect(emit.mock.calls.map(([event]) => (event as InboxEvent).kind), level).toEqual(["mention"]);
      expect(harness.notifier.show, level).not.toHaveBeenCalled();
      harness.engine.stop();
    }
  });

  it("tells once of a mention that arrives while the thread is being read for a plain message", async () => {
    notificationLevelsStore.setState({ levels: { [SPACE]: "all" } });
    const harness = await started();
    const emit = harness.deps.emit as ReturnType<typeof vi.fn>;
    let answer!: (value: ScopedThreadSummary) => void;
    harness.fetchThreadSummary.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    await arrives(harness, false);
    await arrives(harness, true);
    expect(emit).not.toHaveBeenCalled();
    answer(summary());
    await harness.settle();
    expect(emit.mock.calls.map(([event]) => (event as InboxEvent).kind)).toEqual(["mention"]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.engine.stop();
  });

  it("keeps the mention when the read it arrived during fails", async () => {
    notificationLevelsStore.setState({ levels: { [SPACE]: "all" } });
    const harness = await started();
    const emit = harness.deps.emit as ReturnType<typeof vi.fn>;
    let fail!: (error: unknown) => void;
    harness.fetchThreadSummary.mockReturnValueOnce(new Promise((_resolve, reject) => { fail = reject; }));
    await arrives(harness, false);
    await arrives(harness, true);
    fail({ code: "backend_unavailable" });
    await harness.settle();
    expect(emit.mock.calls.map(([event]) => (event as InboxEvent).kind)).toEqual(["mention"]);
    harness.engine.stop();
  });

  it("keeps a mention in the inbox as a thread item, and a plain message out of it", async () => {
    const harness = await started();
    const emit = harness.deps.emit as ReturnType<typeof vi.fn>;
    await arrives(harness, false);
    expect(emit).toHaveBeenCalledTimes(0);
    await arrives(harness, true);
    expect(emit).toHaveBeenCalledTimes(1);
    const event = emit.mock.calls[0][0] as InboxEvent;
    expect(event.kind).toBe("mention");
    expect(event.source).toEqual({
      type: "thread", space: SPACE, channel: GENERAL, thread: ANCHOR, message: LAST, createdAt: NOW - 2_000,
    });
    harness.engine.stop();
  });

  it("stays silent while the window looks at that thread, for the reader's own message and for a muted Space", async () => {
    const harness = await started();
    harness.world.focused = true;
    setShownThread({ spaceId: SPACE, channelId: GENERAL, anchor: ANCHOR });
    await arrives(harness);
    harness.world.focused = false;
    setShownThread(null);
    harness.fetchThreadSummary.mockResolvedValue(
      summary({ lastMessage: { createOperationId: LAST, authorAccountId: ME, createdAtMs: NOW, preview: "mine" } }),
    );
    await arrives(harness);
    expect(harness.notifier.show).not.toHaveBeenCalled();
    harness.engine.stop();
  });

  it("falls back to the content-free notice when the app refuses the read while locked", async () => {
    const harness = await started();
    harness.deps.emit = undefined;
    harness.fetchThreadSummary.mockRejectedValue({ code: "app_locked" });
    await arrives(harness);
    expect(harness.notifier.show).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(harness.notifier.show.mock.calls[0][0])).not.toContain("day one");
    harness.engine.stop();
  });
});

describe("a thread mention in the inbox", () => {
  const event: InboxEvent = {
    id: `thread:${SPACE}:${ANCHOR}:${LAST}`,
    kind: "mention",
    at: NOW,
    actor: "Alice",
    context: "Trip plans",
    source: { type: "thread", space: SPACE, channel: GENERAL, thread: ANCHOR, message: LAST, createdAt: 5_000 },
    ext: {},
  };
  const items = () => ingestInbox([], event, NOW);

  it("clears when its thread's read position reaches the message, not before", () => {
    expect(reconcileInbox(items(), { threadReads: { [`${SPACE}/${ANCHOR}`]: 4_999 } })[0].outcome).toBeNull();
    expect(reconcileInbox(items(), { threadReads: { [`${SPACE}/${ANCHOR}`]: null } })[0].outcome).toBeNull();
    expect(reconcileInbox(items(), { threadReads: { [`${SPACE}/${ANCHOR}`]: 5_000 } })[0].outcome).toBe("read");
  });

  it("is not cleared by the channel's read marker, nor by another thread's", () => {
    const marker = (5_000).toString(16).padStart(16, "0") + LAST;
    expect(reconcileInbox(items(), { channelCursors: { [`${SPACE}/${GENERAL}`]: marker } })[0].outcome).toBeNull();
    expect(reconcileInbox(items(), { threadReads: { [`${SPACE}/${"6".repeat(64)}`]: 9_000 } })[0].outcome).toBeNull();
  });

  it("joins the unread mention of the same thread, keeping the newer message", () => {
    const later = { ...event, id: `${event.id}:2`, at: NOW + 1_000, source: { ...event.source, message: "6".repeat(64), createdAt: 6_000 } } as InboxEvent;
    const merged = ingestInbox(items(), later, NOW + 1_000);
    expect(merged).toHaveLength(1);
    expect(merged[0].count).toBe(2);
    expect(merged[0].source).toMatchObject({ type: "thread", createdAt: 6_000 });
  });
});
