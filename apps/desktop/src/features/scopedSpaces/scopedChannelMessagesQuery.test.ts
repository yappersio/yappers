import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { scopedChannelMessages, scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";

import {
  attachScopedChannelNewest,
  loadOlderScopedChannelMessages,
  loadScopedChannelMessages,
  markScopedChannelRead,
  readNewestScopedMessages,
  retryScopedChannelCatchingUp,
  SCOPED_CATCHING_UP_RETRY_MS,
} from "./scopedChannelMessagesQuery";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { coalesceLoad, scopedChannelMessagesKey, scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { chatLockStore } from "../chatLock/chatLockStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));
vi.mock("./scopedSpaceQueries", () => ({
  fetchScopedSpaceChannels: vi.fn(),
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
    replyTo: null,
  };
}

beforeEach(() => {
  vi.mocked(scopedChannelMessages).mockReset();
  vi.mocked(scopedMarkChannelRead).mockReset();
  vi.mocked(fetchScopedSpaceChannels).mockReset();
});

describe("loadScopedChannelMessages", () => {
  it("review regression supersedes an in-flight older read while newest is attached", async () => {
    const store = createScopedSpaceQueryStore();
    const tail = { messages: [message("1", 2)], nextCursor: "ab" };
    let finishOlder!: (response: typeof tail) => void;
    const pending = new Promise<typeof tail>((resolve) => { finishOlder = resolve; });
    const read = vi.mocked(scopedChannelMessages);
    read.mockResolvedValueOnce(tail).mockReturnValueOnce(pending);
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    const older = loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    finishOlder({ messages: [message("2", 1)], nextCursor: "ac" });
    await older;
    expect(store.getState().entries[KEY]).toMatchObject({ status: "ready", messages: tail.messages, nextCursor: "ab" });
    expect(read).toHaveBeenCalledTimes(2);
  });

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

  it("takes a refreshed page that reaches the channel's start as the whole history", async () => {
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

describe("a channel still catching up (SPC-02)", () => {
  it("reads as the catching-up phase, never as an error, and a later read settles it", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockRejectedValueOnce({
      code: "scoped_channel_catching_up",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);

    const catchingUp = store.getState().entries[KEY];
    expect(catchingUp).toMatchObject({
      kind: "messages",
      status: "catchingUp",
      errorCode: null,
      messages: [],
    });
    if (catchingUp?.kind !== "messages") throw new Error("expected a messages entry");
    expect(scopedListPhase(catchingUp, catchingUp.messages.length)).toBe("catchingUp");

    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("1", 1)],
      nextCursor: null,
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      messages: [message("1", 1)],
      errorCode: null,
    });
  });

  it("keeps scoped_no_channel_access as the error phase", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockRejectedValueOnce({
      code: "scoped_no_channel_access",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);

    const error = store.getState().entries[KEY];
    expect(error).toMatchObject({
      status: "error",
      errorCode: "scoped_no_channel_access",
    });
    expect(scopedListPhase(error ?? null, 0)).toBe("error");
  });

  it("re-reads every five seconds while catching up, and stops when the view goes", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore();
      vi.mocked(scopedChannelMessages).mockRejectedValue({
        code: "scoped_channel_catching_up",
      });
      await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      expect(scopedChannelMessages).toHaveBeenCalledTimes(1);

      const stop = retryScopedChannelCatchingUp(store, SPACE_ID, CHANNEL_ID);
      await vi.advanceTimersByTimeAsync(SCOPED_CATCHING_UP_RETRY_MS);
      expect(scopedChannelMessages).toHaveBeenCalledTimes(2);
      expect(store.getState().entries[KEY]).toMatchObject({ status: "catchingUp" });

      stop();
      await vi.advanceTimersByTimeAsync(SCOPED_CATCHING_UP_RETRY_MS * 3);
      expect(scopedChannelMessages).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a refresh keeps the older pages the reader loaded (P3-C-5)", () => {
  /** Two pages loaded: 5..4 newest, then 3..2 older, with more before them. */
  async function seedTwoPages(store: ReturnType<typeof createScopedSpaceQueryStore>) {
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("5", 5), message("4", 4)],
      nextCursor: "c1",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("3", 3), message("2", 2)],
      nextCursor: "c2",
    });
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
  }

  it("merges the newest page over the cached list and keeps the older cursor", async () => {
    const store = createScopedSpaceQueryStore();
    await seedTwoPages(store);
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("6", 6), message("5", 5)],
      nextCursor: "fresh",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      messages: [message("6", 6), message("5", 5), message("4", 4), message("3", 3), message("2", 2)],
      nextCursor: "c2",
    });
  });

  it("fetches older pages until a burst of new messages meets the cached list", async () => {
    const store = createScopedSpaceQueryStore();
    await seedTwoPages(store);
    vi.mocked(scopedChannelMessages)
      .mockResolvedValueOnce({ messages: [message("8", 8), message("7", 7)], nextCursor: "g1" })
      .mockResolvedValueOnce({ messages: [message("6", 6), message("5", 5)], nextCursor: "g2" });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    expect(scopedChannelMessages).toHaveBeenLastCalledWith(SPACE_ID, CHANNEL_ID, "g1", 2);
    expect(store.getState().entries[KEY]).toMatchObject({
      messages: [
        message("8", 8),
        message("7", 7),
        message("6", 6),
        message("5", 5),
        message("4", 4),
        message("3", 3),
        message("2", 2),
      ],
      nextCursor: "c2",
    });
  });
});

describe("the newest page coalesces (MC3 finding F1-a)", () => {
  function deferred<T>() {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>((settle) => {
      resolve = settle;
    });
    return { promise, resolve };
  }

  it("runs one load in flight plus one trailing load for a burst, and applies each result", async () => {
    const store = createScopedSpaceQueryStore();
    const first = deferred<{ messages: ReturnType<typeof message>[]; nextCursor: null }>();
    const trailing = deferred<{ messages: ReturnType<typeof message>[]; nextCursor: null }>();
    vi.mocked(scopedChannelMessages)
      .mockReturnValueOnce(first.promise as never)
      .mockReturnValueOnce(trailing.promise as never);
    const calls = Array.from({ length: 5 }, () => loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID));
    expect(scopedChannelMessages).toHaveBeenCalledTimes(1);
    first.resolve({ messages: [message("1", 1)], nextCursor: null });
    await vi.waitFor(() => expect(scopedChannelMessages).toHaveBeenCalledTimes(2));
    // The first result is shown without waiting for the trailing load.
    expect(store.getState().entries[KEY]).toMatchObject({ messages: [message("1", 1)] });
    trailing.resolve({ messages: [message("2", 2), message("1", 1)], nextCursor: null });
    await Promise.all(calls);
    expect(scopedChannelMessages).toHaveBeenCalledTimes(2);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      messages: [message("2", 2), message("1", 1)],
    });
  });

  it("keeps an older page the reader loaded while the newest page was in flight", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("5", 5), message("4", 4)],
      nextCursor: "c1",
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    const newest = deferred<{ messages: ReturnType<typeof message>[]; nextCursor: string }>();
    vi.mocked(scopedChannelMessages)
      .mockReturnValueOnce(newest.promise as never)
      .mockResolvedValueOnce({ messages: [message("3", 3), message("2", 2)], nextCursor: "c2" });
    const refresh = loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    // F2: the same key's next load waits out the 200 ms gap before it starts.
    await new Promise((resolve) => setTimeout(resolve, 220));
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, 2);
    newest.resolve({ messages: [message("6", 6), message("5", 5)], nextCursor: "fresh" });
    await refresh;
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      messages: [message("6", 6), message("5", 5), message("4", 4), message("3", 3), message("2", 2)],
      nextCursor: "c2",
    });
  });
});

describe("readNewestScopedMessages (one page read per change notice)", () => {
  it("waits for the cached window's own load and reads the window", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({ messages: [message("1", 1)], nextCursor: null } as never);
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce(
      { messages: [message("3", 3), message("2", 2), message("1", 1)], nextCursor: null } as never);
    // The watcher asks first; the cache's owner starts its load for the same event after it.
    const read = readNewestScopedMessages(store, SPACE_ID, CHANNEL_ID, 2);
    void loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await expect(read).resolves.toEqual([message("3", 3), message("2", 2)]);
    expect(scopedChannelMessages).toHaveBeenCalledTimes(2);
  });

  it("reads the page itself when nothing cached is loading or the load failed", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({ messages: [message("1", 1)], nextCursor: null } as never);
    await expect(readNewestScopedMessages(store, SPACE_ID, CHANNEL_ID, 20)).resolves.toEqual([message("1", 1)]);
    expect(scopedChannelMessages).toHaveBeenLastCalledWith(SPACE_ID, CHANNEL_ID, null, 20);

    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({ messages: [message("1", 1)], nextCursor: null } as never);
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedChannelMessages)
      .mockRejectedValueOnce({ code: "scoped_unavailable" })
      .mockResolvedValueOnce({ messages: [message("2", 2), message("1", 1)], nextCursor: null } as never);
    const read = readNewestScopedMessages(store, SPACE_ID, CHANNEL_ID, 20);
    void loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await expect(read).resolves.toEqual([message("2", 2), message("1", 1)]);
    expect(scopedChannelMessages).toHaveBeenCalledTimes(4);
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

  it("keeps newer messages and the live cursor when an older-page request fails late", async () => {
    const store = createScopedSpaceQueryStore();
    await seed(store);
    let rejectOlder!: (error: unknown) => void;
    vi.mocked(scopedChannelMessages).mockReturnValueOnce(new Promise((_, reject) => {
      rejectOlder = reject;
    }));
    const older = loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({
      messages: [message("3", 3), message("1", 2)],
      nextCursor: null,
    });
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    rejectOlder({ code: "scoped_no_channel_access" });
    await older;
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "error",
      errorCode: "scoped_no_channel_access",
      messages: [message("3", 3), message("1", 2)],
      nextCursor: null,
    });
  });

  it("ignores an older-page failure after an account switch", async () => {
    const store = createScopedSpaceQueryStore();
    await seed(store);
    let rejectOlder!: (error: unknown) => void;
    vi.mocked(scopedChannelMessages).mockReturnValueOnce(new Promise((_, reject) => {
      rejectOlder = reject;
    }));
    const older = loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    store.getState().activateAccount("other");
    rejectOlder({ code: "scoped_no_channel_access" });
    await older;
    expect(store.getState().entries[KEY]).toBeUndefined();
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
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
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
    // Nothing raced the marker, so the patch is the whole story: no second fetch.
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
  });

  it("does nothing when no channels entry is cached", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedMarkChannelRead).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    await markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));
    expect(store.getState().entries[channelsKey]).toBeUndefined();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
  });

  it("skips the patch when a newer channels fetch has replaced the entry meanwhile, then asks again", async () => {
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
    // That fetch may have counted before the marker landed: the list is asked for once more.
    expect(fetchScopedSpaceChannels).toHaveBeenCalledTimes(1);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(store, SPACE_ID);
  });

  it("patches, and asks again, when a channels fetch is still running at the end", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(channelsKey, channelsEntry(1));
    vi.mocked(scopedMarkChannelRead).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    // The running fetch keeps the entry's generation (its own marker), so the patch applies; but
    // what it brings back may predate the marker and would put the count back.
    let finish!: () => void;
    const running = coalesceLoad(
      store,
      channelsKey,
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    await markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));
    expect(store.getState().entries[channelsKey]).toMatchObject({
      channels: [{ ...channel, unreadCount: 0 }],
    });
    expect(fetchScopedSpaceChannels).toHaveBeenCalledTimes(1);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(store, SPACE_ID);
    finish();
    await running;
  });

  it("leaves an entry that was dropped meanwhile dropped, and asks for nothing", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(channelsKey, channelsEntry(1));
    let resolveMark!: (value: { spaceId: string; channelId: string }) => void;
    vi.mocked(scopedMarkChannelRead).mockReturnValue(
      new Promise((resolve) => {
        resolveMark = resolve;
      }),
    );
    const markCall = markScopedChannelRead(store, SPACE_ID, CHANNEL_ID, "c".repeat(64));

    // The Space went away (an account switch, a deleted Space) while the marker was written.
    store.getState().remove(channelsKey);

    resolveMark({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    await markCall;

    expect(store.getState().entries[channelsKey]).toBeUndefined();
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
  });
});

describe("a locked group's messages (#173)", () => {
  const page = (byte: string, locked = false) => ({
    messages: [locked ? { ...message(byte, 1), content: { kind: "locked" as const } } : message(byte, 1)],
    nextCursor: null, locked,
  });
  const status = (seq: number, sessionOpen: boolean): ChatLockStatus => ({
    canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false,
    locked: [`group:${SPACE_ID}`], sessionOpen, seq,
  });
  const shown = (store: ReturnType<typeof createScopedSpaceQueryStore>) => {
    const entry = store.getState().entries[KEY];
    return entry?.kind === "messages" ? entry.messages.map((row) => row.content.kind) : null;
  };
  beforeEach(() => {
    vi.useFakeTimers();
    chatLockStore.setState({ status: null, session: null });
  });
  afterEach(() => {
    chatLockStore.setState({ status: null, session: null });
    vi.useRealTimers();
  });

  it("is not read behind its gate, and shows at once when the gate opens", async () => {
    const store = createScopedSpaceQueryStore();
    chatLockStore.getState().applyStatus(status(1, false));
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(scopedChannelMessages).not.toHaveBeenCalled();
    expect(shown(store)).toBeNull();
    chatLockStore.getState().applyStatus(status(2, true));
    vi.mocked(scopedChannelMessages).mockResolvedValue(page("1"));
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(shown(store)).toEqual(["deleted"]);
  });

  it("never holds placeholder rows, and a late answer from before the unlock changes nothing", async () => {
    const store = createScopedSpaceQueryStore();
    let answer!: (value: ReturnType<typeof page>) => void;
    vi.mocked(scopedChannelMessages)
      .mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }))
      .mockResolvedValue(page("1"));
    // Asked before the first status was known, answered after the gate opened.
    const early = loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    chatLockStore.getState().applyStatus(status(1, false));
    chatLockStore.getState().applyStatus(status(2, true));
    const unlocked = loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    answer(page("1", true));
    await early;
    expect(shown(store)).toBeNull();
    await vi.advanceTimersByTimeAsync(200);
    await unlocked;
    expect(shown(store)).toEqual(["deleted"]);
  });

  it("does not bring the messages back when their read ends after the lock", async () => {
    const store = createScopedSpaceQueryStore();
    chatLockStore.getState().applyStatus(status(1, true));
    let answer!: (value: ReturnType<typeof page>) => void;
    vi.mocked(scopedChannelMessages).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    const reading = loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    chatLockStore.getState().applyStatus(status(2, false));
    store.getState().remove(KEY);
    answer(page("1"));
    await reading;
    expect(shown(store)).toBeNull();
  });

  it("lets go of the loaded rows when an older page comes back locked", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedChannelMessages).mockResolvedValueOnce({ ...page("2"), nextCursor: "ab" })
      .mockResolvedValueOnce(page("1", true));
    await loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(shown(store)).toBeNull();
  });
});
