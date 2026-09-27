import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedChannelMessages, scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";

import {
  loadOlderScopedChannelMessages,
  loadScopedChannelMessages,
  markScopedChannelRead,
} from "./scopedChannelMessagesQuery";
import { scopedChannelMessagesKey, scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const KEY = scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID);

function message(byte: string, createdAtMs: number) {
  return {
    messageId: byte.repeat(64),
    createOperationId: byte.repeat(64),
    authorAccountId: byte.repeat(64),
    authorDeviceId: byte.repeat(64),
    createdAtMs,
    edited: false,
    content: { kind: "deleted" as const },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
  };
}

beforeEach(() => {
  vi.mocked(scopedChannelMessages).mockReset();
  vi.mocked(scopedMarkChannelRead).mockReset();
});

describe("loadScopedChannelMessages", () => {
  it("loads the newest page with before: null and caches its cursor", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValue({
      messages: [message("1", 2)],
      nextCursor: "ab",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelMessages).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, null, 50);
    expect(store.getState().entries[KEY]).toMatchObject({
      kind: "messages",
      status: "ready",
      messages: [message("1", 2)],
      nextCursor: "ab",
    });
  });

  it("replaces (rather than merges into) whatever was cached, on a refresh", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("1", 1), message("2", 2)],
      nextCursor: "old-cursor-ab",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);

    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("3", 3)],
      nextCursor: null,
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);

    const entry = store.getState().entries[KEY];
    expect(entry).toMatchObject({ messages: [message("3", 3)], nextCursor: null });
  });
});

describe("loadOlderScopedChannelMessages", () => {
  async function seed(store: ReturnType<typeof createScopedSpaceQueryStore>) {
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("1", 2)],
      nextCursor: "older-cursor-cd",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
  }

  it("appends the older page onto the end of the newest-first list and advances the cursor", async () => {
    const store = createScopedSpaceQueryStore();
    await seed(store);
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("2", 1)],
      nextCursor: null,
    });
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelMessages).toHaveBeenLastCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      "older-cursor-cd",
      50,
    );
    const entry = store.getState().entries[KEY];
    expect(entry).toMatchObject({
      status: "ready",
      messages: [message("1", 2), message("2", 1)],
      nextCursor: null,
    });
  });

  it("is a no-op when nothing is cached yet", async () => {
    const store = createScopedSpaceQueryStore();
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });

  it("is a no-op once the oldest page is already loaded (nextCursor: null)", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("1", 1)],
      nextCursor: null,
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedChannelMessages).mockClear();
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });

  it("on failure, keeps the already-loaded messages and cursor, and surfaces an error code", async () => {
    const store = createScopedSpaceQueryStore();
    await seed(store);
    vi.mocked(scopedChannelMessages).mockRejectedValueOnce({ code: "scoped_no_channel_access" });
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "error",
      errorCode: "scoped_no_channel_access",
      messages: [message("1", 2)],
      nextCursor: "older-cursor-cd",
    });
  });
});

describe("markScopedChannelRead", () => {
  const channelsKey = scopedChannelsKey(SPACE_ID);
  const channel = {
    channelId: CHANNEL_ID,
    name: "general",
    mode: "read_write" as const,
    channelType: "text" as const,
    isPrivate: false,
    unreadCount: 3,
    categoryId: null,
    topic: null,
    pinnedCount: 0,
  };

  function channelsEntry(generation: number): ScopedSpaceChannelsEntry {
    return {
      kind: "channels",
      spaceId: SPACE_ID,
      status: "ready",
      channels: [channel],
      categories: [],
      requestGeneration: generation,
      errorCode: null,
    };
  }

  it("zeroes the cached channel's unread count after the command resolves", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(channelsKey, channelsEntry(1));
    vi.mocked(scopedMarkChannelRead).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    await markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));
    const entry = store.getState().entries[channelsKey];
    expect(entry).toMatchObject({ channels: [{ ...channel, unreadCount: 0 }] });
  });

  it("does nothing when no channels entry is cached", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedMarkChannelRead).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    await markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));
    expect(store.getState().entries[channelsKey]).toBeUndefined();
  });

  it("skips the patch when a newer channels fetch has replaced the entry meanwhile", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(channelsKey, channelsEntry(1));
    let resolveMark!: (value: { spaceId: string; channelId: string }) => void;
    vi.mocked(scopedMarkChannelRead).mockReturnValue(
      new Promise((resolve) => {
        resolveMark = resolve;
      }),
    );
    const markCall = markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));

    // A newer fetch lands while the mark-read command is still in flight --
    // e.g. a genuinely new message bumped the count back up.
    store.getState().replace(channelsKey, { ...channelsEntry(2), channels: [{ ...channel, unreadCount: 1 }] });

    resolveMark({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    await markCall;

    expect(store.getState().entries[channelsKey]).toMatchObject({
      requestGeneration: 2,
      channels: [{ ...channel, unreadCount: 1 }],
    });
  });
});
