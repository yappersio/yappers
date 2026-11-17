// A channel's unread count from the backend to the sidebar's store (test round
// 1, T40): it rises when a message lands, the list is asked for at once, it falls
// when the channel is read, and neither a burst nor a slow reply leaves a count
// behind. Real store, real invalidation dispatcher, real fetch and mark-read;
// only the two bridges are faked, by a small backend that keeps each channel's
// unseen messages. It counts a channel list when it takes the request (the reply
// may come later) and lands a read marker when its command completes: the order
// that is hardest on the client.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";
import { scopedSpaceChannels, type ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";

import { markScopedChannelReadIfNewest } from "./scopedSpaceActions";
import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedSpacesBridge", () => ({ scopedSpaceChannels: vi.fn() }));
vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const GENERAL = "1".repeat(64);
const TRIPS = "2".repeat(64);
const OPERATION = "c".repeat(64);
const CHANNELS = [
  { channelId: GENERAL, name: "general" },
  { channelId: TRIPS, name: "trips" },
];

/** Each channel's messages the backend has not counted as read. */
let unseen: Record<string, number>;

/** With `slow` set, replies wait here until a test delivers them, oldest first. */
let slow = false;
let pending: { kind: "channels" | "mark"; send: () => void }[] = [];

function reply<T>(kind: "channels" | "mark", settle: () => T): Promise<T> {
  if (!slow) return Promise.resolve(settle());
  return new Promise((resolve) => pending.push({ kind, send: () => resolve(settle()) }));
}

function deliver(kind: "channels" | "mark"): void {
  const index = pending.findIndex((held) => held.kind === kind);
  if (index < 0) throw new Error(`no ${kind} reply is waiting`);
  pending.splice(index, 1)[0]?.send();
}

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function summary(channelId: string, name: string, unreadCount: number): ScopedChannelSummary {
  return {
    channelId,
    name,
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
  };
}

function unreadOf(store: ScopedSpaceQueryStore, channelId: string): number | undefined {
  const entry = store.getState().entries[scopedChannelsKey(SPACE_ID)];
  return entry?.kind === "channels"
    ? entry.channels.find((channel) => channel.channelId === channelId)?.unreadCount
    : undefined;
}

function statusOf(store: ScopedSpaceQueryStore): string | undefined {
  return store.getState().entries[scopedChannelsKey(SPACE_ID)]?.status;
}

function messageIn(channelId: string) {
  return [{ kind: "spaceChannel" as const, spaceId: SPACE_ID, channelId }];
}

/** A store that has the Space's channel list, as the open Space's sidebar has. */
async function storeWithChannels(): Promise<ScopedSpaceQueryStore> {
  const store = createScopedSpaceQueryStore();
  await fetchScopedSpaceChannels(store, SPACE_ID);
  return store;
}

beforeEach(() => {
  unseen = { [GENERAL]: 0, [TRIPS]: 0 };
  slow = false;
  pending = [];
  vi.mocked(scopedSpaceChannels).mockReset();
  vi.mocked(scopedMarkChannelRead).mockReset();
  vi.mocked(scopedSpaceChannels).mockImplementation(() => {
    const channels = CHANNELS.map(({ channelId, name }) =>
      summary(channelId, name, unseen[channelId] ?? 0),
    );
    return reply("channels", () => ({ channels, categories: [] }));
  });
  vi.mocked(scopedMarkChannelRead).mockImplementation((spaceId, channelId) =>
    reply("mark", () => {
      unseen[channelId] = 0;
      return { spaceId, channelId };
    }),
  );
});

describe("a channel's unread count, from the event to the sidebar's store", () => {
  it("rises when a message lands in another channel, and the list is asked for at once", async () => {
    const store = await storeWithChannels();
    expect(unreadOf(store, TRIPS)).toBe(0);
    const asked = vi.mocked(scopedSpaceChannels).mock.calls.length;

    unseen[TRIPS] = 1;
    applyScopedInvalidation(store, messageIn(TRIPS));

    // No timer and no poll stand between the event and the request.
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(asked + 1);
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(1);
    expect(unreadOf(store, GENERAL)).toBe(0);
  });

  it("keeps the counts on screen while the refresh runs, then swaps the new ones in", async () => {
    const store = await storeWithChannels();
    slow = true;
    unseen[TRIPS] = 3;

    applyScopedInvalidation(store, messageIn(TRIPS));
    expect(statusOf(store)).toBe("refreshing");
    expect(unreadOf(store, TRIPS)).toBe(0);

    deliver("channels");
    await flush();
    expect(statusOf(store)).toBe("ready");
    expect(unreadOf(store, TRIPS)).toBe(3);
  });

  it("falls the moment the channel is marked read, with no second fetch", async () => {
    unseen[TRIPS] = 2;
    const store = await storeWithChannels();
    expect(unreadOf(store, TRIPS)).toBe(2);
    const asked = vi.mocked(scopedSpaceChannels).mock.calls.length;

    const marked = await markScopedChannelReadIfNewest(store, SPACE_ID, TRIPS, OPERATION, null);

    expect(marked).toBe(OPERATION);
    expect(unreadOf(store, TRIPS)).toBe(0);
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(asked);
  });

  it("takes a burst of messages with one fetch running and one queued behind it", async () => {
    const store = await storeWithChannels();
    const asked = vi.mocked(scopedSpaceChannels).mock.calls.length;
    slow = true;

    for (const count of [1, 2, 3]) {
      unseen[TRIPS] = count;
      applyScopedInvalidation(store, messageIn(TRIPS));
    }
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(asked + 1);

    deliver("channels");
    await flush();
    // The queued fetch starts once the first has landed, and counts all three.
    expect(scopedSpaceChannels).toHaveBeenCalledTimes(asked + 2);
    expect(unreadOf(store, TRIPS)).toBe(1);
    deliver("channels");
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(3);
  });

  it("leaves a read channel at nothing when a list counted before the marker lands after it", async () => {
    const store = await storeWithChannels();
    slow = true;
    unseen[TRIPS] = 1;
    // The list is asked for while the message is fresh: it counts one unseen message.
    applyScopedInvalidation(store, messageIn(TRIPS));
    const marking = markScopedChannelReadIfNewest(store, SPACE_ID, TRIPS, OPERATION, null);

    deliver("mark");
    await marking;
    expect(unreadOf(store, TRIPS)).toBe(0);

    // The stale list lands over the patch ...
    deliver("channels");
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(1);
    // ... and the list asked for after the marker puts it right.
    deliver("channels");
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(0);
  });

  it("leaves a read channel at nothing when another list began while the marker was written", async () => {
    unseen[TRIPS] = 1;
    const store = await storeWithChannels();
    expect(unreadOf(store, TRIPS)).toBe(1);
    slow = true;
    const marking = markScopedChannelReadIfNewest(store, SPACE_ID, TRIPS, OPERATION, null);

    // A message in another channel starts a fetch before the marker has landed.
    unseen[GENERAL] = 1;
    applyScopedInvalidation(store, messageIn(GENERAL));
    deliver("mark");
    await marking;

    // The generation moved on, so nothing is patched; the list is asked for again.
    deliver("channels");
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(1);
    deliver("channels");
    await flush();
    expect(unreadOf(store, TRIPS)).toBe(0);
    expect(unreadOf(store, GENERAL)).toBe(1);
  });
});
