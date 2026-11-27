import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { parseScopedMessage } from "./scopedMessageDto";
import { scopedSendAttachments } from "./scopedAttachmentsBridge";
import { scopedSendSticker } from "./scopedExpressionsBridge";
import { scopedSendGif, scopedSendMessage } from "./scopedMessagesBridge";
import {
  scopedChannelThreads,
  scopedCreateThread,
  scopedForumTags,
  scopedMarkThreadRead,
  scopedSetForumTags,
  scopedSetThreadFollowing,
  scopedSetThreadHiddenForMe,
  scopedSidebarThreads,
  scopedStartThread,
  scopedThreadMessages,
  scopedUpdateThread,
} from "./scopedThreadsBridge";
import { SCOPED_PERMISSIONS } from "./scopedValidation";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const SPACE = "1".repeat(64);
const CHANNEL = "2".repeat(64);
const ANCHOR = "3".repeat(64);
const THREAD = "4".repeat(64);
const CURSOR = "ab".repeat(20);
/** 32 canonical base64url bytes, the shape the native selection registry issues. */
const SELECTION_TOKEN = `${"B".repeat(42)}A`;

const summary = {
  threadId: THREAD,
  anchor: ANCHOR,
  channelId: CHANNEL,
  creatorAccountId: "5".repeat(64),
  createdAtMs: 1_737_000_000_000,
  title: "Plans",
  archived: false,
  locked: false,
  hidden: false,
  hiddenForMe: false,
  following: true,
  autoArchive: "24h",
  tags: [1, 2],
  standalone: false,
  replyCount: 3,
  lastActivityMs: 1_737_000_100_000,
  lastMessage: { createOperationId: "6".repeat(64), authorAccountId: "7".repeat(64), createdAtMs: 1_737_000_100_000, preview: "see you" },
  unread: 2,
  readAtMs: 1_737_000_050_000,
  canManage: false,
};

const message = {
  messageId: "8".repeat(64),
  createOperationId: ANCHOR,
  authorAccountId: "5".repeat(64),
  authorDeviceId: "9".repeat(64),
  createdAtMs: 1_737_000_000_000,
  edited: false,
  content: { kind: "deleted" as const },
  delivery: null,
  reactions: [],
  pinned: false,
  blockedAuthor: false,
  newcomer: false,
  roleMention: false,
  replyTo: null,
  review: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("a message's thread fields", () => {
  it("reads the thread a message anchors and the thread a message is in", () => {
    const anchor = parseScopedMessage({ ...message, thread: summary });
    expect(anchor.thread?.title).toBe("Plans");
    expect(anchor.thread?.lastMessage?.preview).toBe("see you");
    expect(anchor.threadId).toBeUndefined();
    const inside = parseScopedMessage({ ...message, threadId: ANCHOR });
    expect(inside.threadId).toBe(ANCHOR);
    expect(inside.thread).toBeUndefined();
  });

  it("leaves an ordinary message without either field", () => {
    const plain = parseScopedMessage(message);
    expect("thread" in plain).toBe(false);
    expect("threadId" in plain).toBe(false);
  });

  it("refuses a malformed summary or thread id", () => {
    expect(() => parseScopedMessage({ ...message, threadId: "nope" })).toThrow("threadId is invalid");
    expect(() => parseScopedMessage({ ...message, thread: { ...summary, autoArchive: "5y" } })).toThrow();
    expect(() => parseScopedMessage({ ...message, thread: { ...summary, extra: 1 } })).toThrow();
  });
});

describe("thread reads", () => {
  it("lists a channel's threads", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([summary]);
    const threads = await scopedChannelThreads(SPACE, CHANNEL);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_threads", { spaceId: SPACE, channelId: CHANNEL });
    expect(threads[0].anchor).toBe(ANCHOR);
    expect(threads[0].tags).toEqual([1, 2]);
  });

  it("reads the sidebar's thread rows", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([{ channelId: CHANNEL, threads: [summary], more: 4 }]);
    const rows = await scopedSidebarThreads(SPACE);
    expect(invoke).toHaveBeenCalledWith("scoped_sidebar_threads", { spaceId: SPACE });
    expect(rows).toEqual([{ channelId: CHANNEL, threads: [expect.objectContaining({ anchor: ANCHOR })], more: 4 }]);
  });

  it("pages a thread's messages like a channel page", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ messages: [message], nextCursor: CURSOR, locked: false });
    const page = await scopedThreadMessages(SPACE, CHANNEL, ANCHOR, CURSOR, 50);
    expect(invoke).toHaveBeenCalledWith("scoped_thread_messages", {
      spaceId: SPACE,
      channelId: CHANNEL,
      anchor: ANCHOR,
      before: CURSOR,
      limit: 50,
    });
    expect(page.nextCursor).toBe(CURSOR);
    vi.mocked(invoke).mockResolvedValueOnce({ messages: [], nextCursor: null, locked: false });
    await scopedThreadMessages(SPACE, CHANNEL, ANCHOR, null, 50);
    expect(vi.mocked(invoke).mock.calls[1][1]).not.toHaveProperty("before");
  });

  it("refuses a bad id before asking the backend", async () => {
    await expect(scopedThreadMessages(SPACE, CHANNEL, "bad", null, 10)).rejects.toThrow("anchor is invalid");
    await expect(scopedChannelThreads("bad", CHANNEL)).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("thread writes", () => {
  it("makes a thread on a message, with a title of 1 to 100 characters", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: THREAD });
    await expect(scopedCreateThread(SPACE, CHANNEL, ANCHOR, "   ")).rejects.toThrow("Thread title is invalid");
    await expect(scopedCreateThread(SPACE, CHANNEL, ANCHOR, "x".repeat(101))).rejects.toThrow("Thread title is invalid");
    await scopedCreateThread(SPACE, CHANNEL, ANCHOR, "Plans");
    expect(invoke).toHaveBeenCalledWith("scoped_create_thread", {
      spaceId: SPACE, channelId: CHANNEL, anchor: ANCHOR, title: "Plans",
    });
  });

  it("starts a standalone thread or a forum post with tags", async () => {
    vi.mocked(invoke).mockResolvedValue({ threadId: THREAD, anchor: ANCHOR });
    const started = await scopedStartThread(SPACE, CHANNEL, "Post", "body", [1, 3]);
    expect(started).toEqual({ threadId: THREAD, anchor: ANCHOR });
    expect(invoke).toHaveBeenCalledWith("scoped_start_thread", {
      spaceId: SPACE, channelId: CHANNEL, title: "Post", text: "body", tags: [1, 3],
    });
    await scopedStartThread(SPACE, CHANNEL, "Thread", "first");
    expect(vi.mocked(invoke).mock.calls[1][1]).not.toHaveProperty("tags");
    await expect(scopedStartThread(SPACE, CHANNEL, "Post", "  ")).rejects.toThrow("Thread text is invalid");
    await expect(scopedStartThread(SPACE, CHANNEL, "Post", "x", [1, 2, 3, 4, 5, 6])).rejects.toThrow("Thread tags are invalid");
  });

  it("changes only the fields it is given, by the settings record's id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: THREAD });
    await scopedUpdateThread(SPACE, CHANNEL, THREAD, { archived: true });
    expect(invoke).toHaveBeenCalledWith("scoped_update_thread", {
      spaceId: SPACE, channelId: CHANNEL, threadId: THREAD, update: { archived: true },
    });
    await expect(scopedUpdateThread(SPACE, CHANNEL, THREAD, { title: "" })).rejects.toThrow("Thread title is invalid");
    // @ts-expect-error `unknown` is a value this build reads, never one it writes.
    await expect(scopedUpdateThread(SPACE, CHANNEL, THREAD, { autoArchive: "unknown" })).rejects.toThrow("autoArchive is invalid");
  });

  it("keeps the local follow, hide-for-me and read state on the anchor", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await scopedSetThreadFollowing(SPACE, ANCHOR, true);
    await scopedSetThreadHiddenForMe(SPACE, ANCHOR, true);
    await scopedMarkThreadRead(SPACE, CHANNEL, ANCHOR);
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["scoped_set_thread_following", { spaceId: SPACE, anchor: ANCHOR, following: true }],
      ["scoped_set_thread_hidden_for_me", { spaceId: SPACE, anchor: ANCHOR, hidden: true }],
      ["scoped_mark_thread_read", { spaceId: SPACE, channelId: CHANNEL, anchor: ANCHOR }],
    ]);
  });
});

describe("forum tags", () => {
  it("reads and writes a forum's tags", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ tags: [{ id: 1, name: "Bug", emoji: null }], requireTag: true });
    const tags = await scopedForumTags(SPACE, CHANNEL);
    expect(tags).toEqual({ tags: [{ id: 1, name: "Bug", emoji: null }], requireTag: true });
    vi.mocked(invoke).mockResolvedValueOnce({ operationId: THREAD });
    await scopedSetForumTags(SPACE, CHANNEL, tags);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_forum_tags", { spaceId: SPACE, channelId: CHANNEL, tags });
  });

  it("keeps to 20 tags and 20 characters a name", async () => {
    const many = Array.from({ length: 21 }, (_, id) => ({ id, name: "t", emoji: null }));
    await expect(scopedSetForumTags(SPACE, CHANNEL, { tags: many, requireTag: false })).rejects.toThrow("Forum tags are invalid");
    await expect(
      scopedSetForumTags(SPACE, CHANNEL, { tags: [{ id: 1, name: "n".repeat(21), emoji: null }], requireTag: false }),
    ).rejects.toThrow("Forum tag name is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("sending into a thread", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockResolvedValue({ messageId: "a".repeat(64), operationId: "b".repeat(64) });
  });

  it("names the thread on a text message, a GIF, a sticker and an attachment", async () => {
    await scopedSendMessage(SPACE, CHANNEL, "hi", null, [], [], null, ANCHOR);
    expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ thread: ANCHOR, text: "hi" });
    await scopedSendGif(SPACE, CHANNEL, { id: "g", title: "t", animatedUrl: "https://x/a.gif", stillUrl: "https://x/s.png", width: 1, height: 1 } as never, null, ANCHOR);
    expect(vi.mocked(invoke).mock.calls[1][1]).toMatchObject({ thread: ANCHOR });
    await scopedSendSticker(SPACE, CHANNEL, { kind: "space", packItem: "p" } as never, null, ANCHOR);
    expect(vi.mocked(invoke).mock.calls[2][1]).toMatchObject({ thread: ANCHOR });
    await scopedSendAttachments(SPACE, CHANNEL, null, { selectionToken: SELECTION_TOKEN, generation: 1 }, null, [], [], ANCHOR);
    expect(vi.mocked(invoke).mock.calls[3][1]).toMatchObject({ thread: ANCHOR });
  });

  it("sends a channel message without a thread key", async () => {
    await scopedSendMessage(SPACE, CHANNEL, "hi");
    expect(vi.mocked(invoke).mock.calls[0][1]).not.toHaveProperty("thread");
  });

  it("refuses a thread that is not an id", async () => {
    await expect(scopedSendMessage(SPACE, CHANNEL, "hi", null, [], [], null, "bad")).rejects.toThrow("thread is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("the thread permissions", () => {
  it("are named by the backend, in ascending order", () => {
    for (const name of ["create_threads", "send_in_threads", "manage_threads"] as const) {
      expect(SCOPED_PERMISSIONS).toContain(name);
    }
    expect([...SCOPED_PERMISSIONS]).toEqual([...SCOPED_PERMISSIONS].sort());
  });
});
