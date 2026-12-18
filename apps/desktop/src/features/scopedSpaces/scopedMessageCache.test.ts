// Audit FE-01 and FE-04 at the query store: a channel's older loaded rows see later edits,
// deletions, reactions and pins (locally at once, remotely once the reader looks at them), and
// the rows one channel keeps stay bounded however long it stays open or however far it pages.
// The backend is a small in-memory channel that pages exactly as `scoped_channel_messages` and
// `scoped_channel_messages_around` do (newest first, cursor = "strictly older than").

import { beforeEach, describe, expect, it, vi } from "vitest";

import { attachmentPresentation, loadInlineAttachment } from "../../shared/ui/viewer/inlineAttachmentPreview";
import { automaticPhotoAllowed } from "../../shared/files/autoDownloadPolicy";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { TimelinePosition } from "../../shared/ui/composite/timeline/TimelinePosition";
import {
  scopedChannelMessages,
  scopedChannelMessagesAround,
  scopedDeleteMessage,
  scopedEditMessage,
  scopedPinMessage,
  scopedSetReaction,
} from "../../bridge/scopedMessagesBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";

import { jumpToScopedMessage } from "./scopedSearchJump";
import * as messagesQuery from "./scopedChannelMessagesQuery";
import { setScopedPinAction, setScopedReactionAction } from "./scopedReactionActions";
import { deleteScopedMessageAction, editScopedMessageAction } from "./scopedSpaceActions";
import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import {
  createScopedSpaceQueryStore,
  type ScopedChannelMessagesEntry,
  type ScopedSpaceQueryStore,
} from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedChannelMessagesAround: vi.fn(),
  scopedEditMessage: vi.fn(),
  scopedDeleteMessage: vi.fn(),
  scopedSetReaction: vi.fn(),
  scopedPinMessage: vi.fn(),
  scopedUnpinMessage: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedSpaceChannels: vi.fn(),
  scopedListSpaces: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));
vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("../screenShare/streamersStore", () => ({
  streamers: { refreshCached: vi.fn(), refreshAllCached: vi.fn() },
}));
vi.mock("./scopedSpacesDashboardQuery", () => ({ scheduleScopedSpacesDashboardRefresh: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const KEY = scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID);
const PAGE = 50;

function id(index: number): string {
  return index.toString(16).padStart(64, "0");
}

function row(index: number, text = `message ${index}`): ScopedMessage {
  return {
    messageId: id(index),
    createOperationId: id(index),
    authorAccountId: "d".repeat(64),
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1_000_000 + index,
    edited: false,
    content: { kind: "available", text, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

/** One channel's history, oldest first, paged as the backend pages it. */
function fakeChannel(count: number, text?: (index: number) => string) {
  const rows: ScopedMessage[] = [];
  const append = () => {
    const index = rows.length + 1;
    rows.push(row(index, text?.(index)));
  };
  for (let index = 0; index < count; index += 1) append();
  const cursor = (offset: number) => offset.toString(16).padStart(8, "0");
  const indexOf = (operation: string) =>
    rows.findIndex((candidate) => candidate.createOperationId === operation);
  const update = (operation: string, change: (message: ScopedMessage) => ScopedMessage) => {
    const at = indexOf(operation);
    rows[at] = change(rows[at]);
  };
  const channel = {
    rows,
    append,
    reads: 0,
    page(before: string | null, limit: number) {
      channel.reads += 1;
      const end = before === null ? rows.length : Number.parseInt(before, 16);
      const start = Math.max(0, end - limit);
      return { messages: rows.slice(start, end).reverse(), nextCursor: start > 0 ? cursor(start) : null };
    },
    around(operation: string, limit: number) {
      channel.reads += 1;
      const at = indexOf(operation);
      if (at < 0) throw { code: "scoped_not_found" };
      const end = Math.min(rows.length, at + 1 + Math.floor(limit / 2));
      const start = Math.max(0, end - limit);
      return {
        messages: rows.slice(start, end).reverse(),
        nextCursor: start > 0 ? cursor(start) : null,
        hasNewer: end < rows.length,
      };
    },
    edit(operation: string, text: string) {
      update(operation, (message) => ({
        ...message,
        edited: true,
        content: { kind: "available", text, attachments: [] },
      }));
    },
    remove(operation: string) {
      update(operation, (message) => ({ ...message, edited: false, content: { kind: "deleted" } }));
    },
    react(operation: string, emoji: string) {
      // Someone else had reacted with it too: the backend holds two.
      const reactions = [{ emoji, count: 2, reactedByMe: true }];
      update(operation, (message) => ({ ...message, reactions }));
    },
    pin(operation: string) {
      update(operation, (message) => ({ ...message, pinned: true }));
    },
  };
  vi.mocked(scopedChannelMessages).mockImplementation(async (_space, _channel, before, limit) =>
    channel.page(before, limit),
  );
  vi.mocked(scopedChannelMessagesAround).mockImplementation(async (_space, _channel, operation, limit) =>
    channel.around(operation, limit),
  );
  return channel;
}

function entryOf(store: ScopedSpaceQueryStore): ScopedChannelMessagesEntry {
  const entry = store.getState().entries[KEY];
  if (entry?.kind !== "messages") throw new Error("no messages entry");
  return entry;
}

function shown(store: ScopedSpaceQueryStore, index: number): ScopedMessage | undefined {
  return entryOf(store).messages.find((message) => message.messageId === id(index));
}

async function loadPages(store: ScopedSpaceQueryStore, pages: number): Promise<void> {
  store.getState().retain(store.getState().accountId ?? "", scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
  await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
  for (let page = 1; page < pages; page += 1) {
    await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
  }
}

/**
 * The reader's top row in the timeline (what `HubTimeline` reports), or null at the newest. A
 * build without the reader note (before FE-01) simply never hears it.
 */
function readerAt(store: ScopedSpaceQueryStore, index: number | null): void {
  const note = (messagesQuery as Record<string, unknown>).noteScopedReader;
  if (typeof note === "function") note(store, SPACE_ID, CHANNEL_ID, index === null ? null : id(index));
}

function channelChanged(store: ScopedSpaceQueryStore): void {
  applyScopedInvalidation(store, [{ kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID }]);
}

beforeEach(() => {
  vi.mocked(scopedChannelMessages).mockReset();
  vi.mocked(scopedChannelMessagesAround).mockReset();
  vi.mocked(scopedEditMessage).mockReset();
  vi.mocked(scopedDeleteMessage).mockReset();
  vi.mocked(scopedSetReaction).mockReset();
  vi.mocked(scopedPinMessage).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset().mockResolvedValue({ channels: [], categories: [] });
});

describe("FE-01: rows on older loaded pages see later edits and deletions", () => {
  it("a local edit of a message on an older page shows once the edit completes", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    await loadPages(store, 2);
    expect(shown(store, 30)?.content).toMatchObject({ text: "message 30" });
    vi.mocked(scopedEditMessage).mockImplementation(async (_space, _channel, operation, text) => {
      channel.edit(operation, text);
      return { messageId: operation, operationId: "f".repeat(64) };
    });

    const result = await editScopedMessageAction(store, SPACE_ID, CHANNEL_ID, id(30), "fixed typo");
    expect(result).toEqual({ ok: true });

    expect(shown(store, 30)).toMatchObject({ edited: true, content: { text: "fixed typo" } });
  });

  it("a local delete of a message on an older page shows its tombstone", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    await loadPages(store, 2);
    vi.mocked(scopedDeleteMessage).mockImplementation(async (_space, _channel, operation) => {
      channel.remove(operation);
      return { operationId: "f".repeat(64) };
    });

    expect(await deleteScopedMessageAction(store, SPACE_ID, CHANNEL_ID, id(25))).toEqual({ ok: true });

    expect(shown(store, 25)?.content).toEqual({ kind: "deleted" });
  });

  it("a local reaction and pin on an older page are what the backend holds afterwards", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    await loadPages(store, 2);
    vi.mocked(scopedSetReaction).mockImplementation(async (_space, _channel, messageId, emoji) => {
      channel.react(messageId, emoji);
      return { operationId: "f".repeat(64) };
    });
    vi.mocked(scopedPinMessage).mockImplementation(async (_space, _channel, messageId) => {
      channel.pin(messageId);
      return { operationId: "f".repeat(64) };
    });

    await setScopedReactionAction(store, SPACE_ID, CHANNEL_ID, id(40), "+1", true);
    await setScopedPinAction(store, SPACE_ID, CHANNEL_ID, id(41), true);

    expect(shown(store, 40)?.reactions).toEqual([{ emoji: "+1", count: 2, reactedByMe: true }]);
    expect(shown(store, 41)?.pinned).toBe(true);
  });

  it("a remote edit and delete on an older page show while the reader looks at that page", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    await loadPages(store, 2);
    readerAt(store, 35);
    channel.edit(id(36), "edited elsewhere");
    channel.remove(id(38));

    channelChanged(store);

    await vi.waitFor(() => {
      expect(shown(store, 36)).toMatchObject({ edited: true, content: { text: "edited elsewhere" } });
      expect(shown(store, 38)?.content).toEqual({ kind: "deleted" });
    });
  });

  it("a remote reaction, pin and arrived content on an older page show while it is looked at", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    channel.rows[44] = { ...channel.rows[44], content: { kind: "contentPending" } };
    await loadPages(store, 2);
    expect(shown(store, 45)?.content).toEqual({ kind: "contentPending" });
    readerAt(store, 40);
    channel.react(id(41), "+1");
    channel.pin(id(42));
    channel.edit(id(45), "arrived later");
    channel.rows[44] = { ...channel.rows[44], edited: false };

    channelChanged(store);

    await vi.waitFor(() => {
      expect(shown(store, 41)?.reactions).toEqual([{ emoji: "+1", count: 2, reactedByMe: true }]);
      expect(shown(store, 42)?.pinned).toBe(true);
      expect(shown(store, 45)?.content).toMatchObject({ kind: "available", text: "arrived later" });
    });
  });

  it("upgrades the same visible row through late image metadata and download completion in a burst", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore();
      const channel = fakeChannel(120);
      await loadPages(store, 2);
      readerAt(store, 40);
      const file = { originOperationId: id(900), fileName: "photo", mediaType: "application/octet-stream",
        plaintextBytes: 0, ciphertextBytes: 120, state: "pending" as const };
      const update = async (state: "pending" | "not_downloaded" | "available") => {
        const image = state === "pending" ? file : {
          ...file, fileName: "photo.jpg", mediaType: "image/jpeg", plaintextBytes: 100, state,
        };
        channel.rows[44] = { ...channel.rows[44], content: { kind: "available", text: null, attachments: [image] } };
        await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
        await vi.advanceTimersByTimeAsync(0);
      };
      const download = vi.fn(async () => false);
      const thumbnail = vi.fn(async () => "blob:photo");
      const presentations: string[] = [];
      const previews: Promise<unknown>[] = [];
      let previous: unknown;
      const stop = store.subscribe(() => {
        const row = shown(store, 45);
        const attachment = row?.content.kind === "available" ? row.content.attachments[0] : undefined;
        if (!attachment || previous === attachment) return;
        previous = attachment;
        const source = { ...attachment, sizeBytes: attachment.plaintextBytes, load: vi.fn() };
        presentations.push(attachmentPresentation(source));
        const allowed = automaticPhotoAllowed("trusted", { mobile: false, network: "unknown", trustedSender: true });
        if (attachment.state === "available" || (allowed && attachment.state === "not_downloaded")) {
          previews.push(loadInlineAttachment(source, attachment.state === "available" ? undefined : download,
            () => true, thumbnail));
        }
      });
      await update("pending");
      await update("not_downloaded");
      await vi.advanceTimersByTimeAsync(1100);
      expect(download).toHaveBeenCalledExactlyOnceWith("automatic", {
        fileName: "photo.jpg", mediaType: "image/jpeg", plaintextBytes: 100,
      });
      await update("available");
      await vi.advanceTimersByTimeAsync(1100);
      stop();
      expect(presentations).toEqual(["file", "image", "image"]);
      expect(await Promise.all(previews)).toEqual([null, { kind: "image", url: "blob:photo" }]);
      expect(thumbnail).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it("a remote change the reader is not looking at is read once the reader scrolls to it", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(120);
    await loadPages(store, 2);
    readerAt(store, null);
    channel.edit(id(30), "edited elsewhere");
    channelChanged(store);
    await vi.waitFor(() => expect(channel.reads).toBe(3));
    expect(shown(store, 30)).toMatchObject({ content: { text: "message 30" } });

    readerAt(store, 31);

    await vi.waitFor(() => expect(shown(store, 30)).toMatchObject({ content: { text: "edited elsewhere" } }));
    // The rows below the newest page were read again once, when the reader came to them.
    expect(channel.reads).toBe(4);
  });
});

describe("FE-04: the rows one channel keeps stay bounded", () => {
  it("catches up on a quick manual return when the final newer page predates an arrival", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore();
      const channel = fakeChannel(2050);
      await loadPages(store, 13);
      expect(entryOf(store).messages[0].messageId).toBe(id(2000));
      readerAt(store, 1988);
      await vi.advanceTimersByTimeAsync(0);
      const snapshot = channel.around(id(2000), messagesQuery.SCOPED_NEWER_READ_LIMIT);
      let release!: (page: typeof snapshot) => void;
      vi.mocked(scopedChannelMessagesAround).mockReturnValueOnce(new Promise((resolve) => { release = resolve; }));
      const pending = messagesQuery.loadNewerScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);

      channel.append();
      channelChanged(store);
      await vi.advanceTimersByTimeAsync(0);
      expect(entryOf(store).messages[0].messageId).toBe(id(2018));
      expect(entryOf(store).hasNewer).toBe(true);
      const reads = channel.reads;

      release(snapshot);
      await vi.advanceTimersByTimeAsync(0);
      // Reach the bottom before the delayed reader refresh around 2038 can run.
      readerAt(store, 2038);
      readerAt(store, null);
      await vi.advanceTimersByTimeAsync(1000);
      expect(await pending).toBe(true);
      expect(entryOf(store)).toMatchObject({ status: "ready", hasNewer: false });
      expect(entryOf(store).messages[0].messageId).toBe(id(2051));
      expect(channel.reads).toBe(reads + 1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("review regression ignores a held older page after a failed background refresh and Jump to newest at the retention limit", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(2050);
    await loadPages(store, 12);
    const before = entryOf(store);
    expect(before.messages).toHaveLength(600);
    const heldPage = channel.page(before.nextCursor, PAGE);
    let release!: (page: typeof heldPage) => void;
    vi.mocked(scopedChannelMessages).mockReturnValueOnce(new Promise((resolve) => { release = resolve; }));
    const older = messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedChannelMessages).mockRejectedValueOnce({ code: "scoped_internal" });
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(entryOf(store)).toMatchObject({ status: "error", paging: "older" });

    expect(await messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID)).toBe(true);
    release(heldPage);
    expect(await older).toBe(false);
    expect(entryOf(store).messages).toEqual(before.messages);
    expect(entryOf(store).hasNewer).toBe(false);
    expect(entryOf(store).messages[0]?.messageId).toBe(id(2050));
  });

  it("review regression retires a held newer page without blocking the next older page at the live bottom", async () => {
    vi.useFakeTimers();
    try {
      const store = createScopedSpaceQueryStore();
      const channel = fakeChannel(2050);
      await loadPages(store, 12);
      expect(entryOf(store).messages).toHaveLength(600);
      expect(entryOf(store).messages[0]?.messageId).toBe(id(2050));

      readerAt(store, 1550);
      channel.append();
      await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      expect(entryOf(store).hasNewer).toBe(true);
      expect(entryOf(store).messages[0]?.messageId).toBe(id(2050));

      readerAt(store, 2038);
      const olderEdge = entryOf(store).messages[0].createOperationId;
      const snapshot = channel.around(olderEdge, messagesQuery.SCOPED_NEWER_READ_LIMIT);
      let release!: (page: typeof snapshot) => void;
      vi.mocked(scopedChannelMessagesAround).mockImplementation(async (_space, _channel, operation, limit) =>
        operation === olderEdge && limit === messagesQuery.SCOPED_NEWER_READ_LIMIT
          ? new Promise((resolve) => { release = resolve; })
          : channel.around(operation, limit));
      const pending = messagesQuery.loadNewerScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      expect(entryOf(store)).toMatchObject({ status: "loadingMore", paging: "newer", hasNewer: true });

      channel.append();
      const refresh = messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      await vi.advanceTimersByTimeAsync(2000);
      await refresh;
      expect(entryOf(store)).toMatchObject({ status: "loadingMore", paging: "newer", hasNewer: false });
      expect(entryOf(store).messages[0]?.messageId).toBe(id(2052));

      readerAt(store, null);
      expect(await messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID)).toBe(true);
      release(snapshot);
      expect(await pending).toBe(false);
      await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      expect(await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID)).toBe(true);
      expect(entryOf(store)).toMatchObject({ status: "ready", paging: undefined });
    } finally {
      vi.useRealTimers();
    }
  });

  it("refuses both page directions during reattachment and accepts one read on the next gesture after failure", async () => {
    const store = createScopedSpaceQueryStore();
    fakeChannel(2000);
    await loadPages(store, 1);
    await jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
      isCurrent: () => true,
    });
    const older = vi.mocked(scopedChannelMessages);
    const newer = vi.mocked(scopedChannelMessagesAround);
    let fail!: (error: unknown) => void;
    older.mockReturnValueOnce(new Promise((_, reject) => { fail = reject; }));
    const jump = messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    const before = older.mock.calls.length;
    const beforeNewer = newer.mock.calls.length;
    expect(await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID)).toBe(false);
    expect(await messagesQuery.loadNewerScopedChannelMessages(store, SPACE_ID, CHANNEL_ID)).toBe(false);
    expect(older).toHaveBeenCalledTimes(before);
    expect(newer).toHaveBeenCalledTimes(beforeNewer);
    fail({ code: "scoped_internal" });
    expect(await jump).toBe(false);
    expect(await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID)).toBe(true);
    expect(older).toHaveBeenCalledTimes(before + 1);
  });

  it.each(["initial first", "confirmation first", "initial fails before confirmation"] as const)(
    "follows a confirmed Space send from detached history when the %s response arrives",
    async (order) => {
      const store = createScopedSpaceQueryStore();
      const channel = fakeChannel(2000);
      await loadPages(store, 1);
      await jumpToScopedMessage({
        store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
        isCurrent: () => true,
      });
      const viewport = { scrollTop: 0, scrollHeight: 1800, clientHeight: 600 };
      const position = new TimelinePosition(undefined, true);
      position.reconcile(viewport, 20, null, false, () => null);
      viewport.scrollTop = 350;
      position.reconcile(viewport, 20, "down", false, () => null);
      let finish!: () => void;
      let fail!: (error: unknown) => void;
      const oldPage = channel.page(null, PAGE);
      vi.mocked(scopedChannelMessages).mockReturnValueOnce(new Promise((resolve, reject) => {
        finish = () => resolve(oldPage);
        fail = reject;
      }));
      const request = {};
      position.follow(request, true);
      const initial = messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID)
        .then((attached) => position.finishNewest(request, attached));
      if (order === "initial fails before confirmation") {
        fail({ code: "scoped_internal" });
        await initial;
        expect(position.awaitingNewest).toBe(false);
      }
      channel.append();
      const replacement = {};
      expect(position.followingWriter).toBe(true);
      position.follow(replacement, true);
      const confirmed = messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
      if (order === "initial first") finish();
      expect(await confirmed).toBe(true);
      position.windowChanged(entryOf(store).hasNewer === true);
      if (order === "confirmation first") finish();
      await initial;
      position.reconcile(viewport, 20, null, false, () => null);
      expect(entryOf(store).messages[0].messageId).toBe(id(2001));
      expect(viewport.scrollTop).toBe(1200);
    },
  );

  it("a channel open through 900 arrivals keeps a bounded window", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(100);
    await loadPages(store, 2);
    let most = 0;
    for (let arrival = 0; arrival < 900; arrival += 1) {
      channel.append();
      await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      most = Math.max(most, entryOf(store).messages.length);
    }
    expect(most).toBeLessThanOrEqual(12 * PAGE);
    const entry = entryOf(store);
    // Still the newest end, and the history behind it still loads.
    expect(entry.messages[0].messageId).toBe(id(1000));
    expect(entry.nextCursor).not.toBeNull();
  });

  it("paging far up keeps a bounded window, and paging back down reaches the newest", async () => {
    const store = createScopedSpaceQueryStore();
    fakeChannel(3_000);
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    let most = 0;
    for (let page = 0; page < 40; page += 1) {
      await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
      most = Math.max(most, entryOf(store).messages.length);
    }
    expect(most).toBeLessThanOrEqual(12 * PAGE);
    expect(entryOf(store).messages.at(-1)?.messageId).toBe(id(3_000 - 41 * PAGE + 1));
    expect(entryOf(store).hasNewer).toBe(true);

    const loadNewer = (messagesQuery as Record<string, unknown>).loadNewerScopedChannelMessages;
    if (typeof loadNewer !== "function") throw new Error("loadNewerScopedChannelMessages is missing");
    for (let page = 0; page < 80 && entryOf(store).hasNewer === true; page += 1) {
      await loadNewer(store, SPACE_ID, CHANNEL_ID);
      most = Math.max(most, entryOf(store).messages.length);
    }
    expect(most).toBeLessThanOrEqual(12 * PAGE);
    expect(entryOf(store).hasNewer).toBe(false);
    expect(entryOf(store).messages[0].messageId).toBe(id(3_000));
    // Every row between the window's ends is there, in order: nothing was skipped on the way.
    const indexes = entryOf(store).messages.map((message) => Number.parseInt(message.messageId, 16));
    expect(indexes).toEqual(indexes.map((_, at) => 3_000 - at));
  });

  it("leaves detached history retryable when a newer page makes no progress", async () => {
    const store = createScopedSpaceQueryStore();
    fakeChannel(2_000);
    await loadPages(store, 1);
    await jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
      isCurrent: () => true,
    });
    const before = entryOf(store);
    vi.mocked(scopedChannelMessagesAround).mockResolvedValueOnce({
      messages: [before.messages[0]], nextCursor: before.nextCursor, hasNewer: true, locked: false,
    });
    await messagesQuery.loadNewerScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(entryOf(store)).toMatchObject({ status: "error", paging: "newer", hasNewer: true, messages: before.messages });
    await messagesQuery.loadNewerScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    expect(entryOf(store).status).toBe("ready");
    expect(entryOf(store).messages[0].messageId).not.toBe(before.messages[0].messageId);
  });

  it("jumps directly to an unloaded reply and returns to the live newest page", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(2_000);
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    const reads = channel.reads;
    expect(shown(store, 203)).toBeUndefined();
    expect(await jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
      isCurrent: () => true,
    })).toBe("loaded");
    expect(channel.reads).toBe(reads + 1);
    expect(shown(store, 203)?.messageId).toBe(id(203));
    expect(entryOf(store).hasNewer).toBe(true);
    channel.append();
    const newest = messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await newest;
    expect(entryOf(store).hasNewer).toBe(false);
    expect(entryOf(store).messages[0]?.messageId).toBe(id(2_001));
    expect(channel.reads).toBe(reads + 2);
  });

  it("keeps the current page when the target disappears or a newer jump wins", async () => {
    const store = createScopedSpaceQueryStore();
    fakeChannel(2_000);
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    const jump = (index: number, isCurrent = () => true) => jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(index) }, isCurrent,
    });
    expect(await jump(0)).toBe("missing");
    let current = true;
    const first = jump(203, () => current);
    current = false;
    expect(await first).toBe("stale");
    expect(entryOf(store).messages[0]?.messageId).toBe(id(2_000));
  });

  it("a send at the live tail cancels a pending quote jump before it can replace the window", async () => {
    const store = createScopedSpaceQueryStore();
    fakeChannel(1_000);
    await loadPages(store, 1);
    const jump = jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
      isCurrent: () => true,
    });
    await messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    expect(await jump).toBe("stale");
    expect(entryOf(store).messages[0]?.messageId).toBe(id(1_000));
  });

  it("includes a send confirmed while returning from a detached page", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(1_000);
    await loadPages(store, 1);
    await jumpToScopedMessage({
      store, spaceId: SPACE_ID, channelId: CHANNEL_ID, target: { createOperationId: id(203) },
      isCurrent: () => true,
    });
    const beforeSend = channel.page(null, PAGE);
    let finish!: () => void;
    vi.mocked(scopedChannelMessages).mockImplementationOnce(() => new Promise((resolve) => {
      finish = () => resolve(beforeSend);
    }));
    const returning = messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    channel.append();
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    finish();
    await returning;
    expect(entryOf(store).hasNewer).toBe(false);
    expect(entryOf(store).messages[0]?.messageId).toBe(id(1_001));
  });

  it("far up, a change reads only the rows around the reader; the jump shows the newest", async () => {
    const store = createScopedSpaceQueryStore();
    const channel = fakeChannel(2_000);
    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    for (let page = 0; page < 20; page += 1) {
      await messagesQuery.loadOlderScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    }
    expect(entryOf(store).hasNewer).toBe(true);
    readerAt(store, 1_000);
    channel.append();
    channel.edit(id(1_001), "edited elsewhere");
    const reads = channel.reads;

    await messagesQuery.loadScopedChannelMessages(store, SPACE_ID, CHANNEL_ID);
    await vi.waitFor(() => expect(shown(store, 1_001)?.content).toMatchObject({ text: "edited elsewhere" }));
    // One read around the reader; the newest page, not shown, is not read.
    expect(channel.reads).toBe(reads + 1);
    expect(shown(store, 2_001)).toBeUndefined();

    await messagesQuery.attachScopedChannelNewest(store, SPACE_ID, CHANNEL_ID);
    expect(entryOf(store)).toMatchObject({ hasNewer: false, status: "ready" });
    expect(entryOf(store).messages.map((message) => message.messageId)).toEqual(
      Array.from({ length: PAGE }, (_, at) => id(2_001 - at)),
    );
  });
});
