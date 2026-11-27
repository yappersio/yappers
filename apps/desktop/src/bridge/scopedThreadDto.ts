import { BridgeValidationError } from "./commandErrors";
// The thread shapes of the scoped bridge (docs/design/threads.md), mirroring
// `ScopedThreadSummaryDto` and its siblings in
// `src-tauri/src/state/scoped_threads.rs`. A message carries one summary when
// it anchors a thread, and the thread commands return the same shape.

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U16_MAX,
} from "./scopedValidation";

/** How long a thread may stay quiet before it archives itself; `unknown` is a value this build does not know. */
export const SCOPED_THREAD_AUTO_ARCHIVES = ["1h", "24h", "3d", "1w", "unknown"] as const;
export type ScopedThreadAutoArchive = (typeof SCOPED_THREAD_AUTO_ARCHIVES)[number];

/** The auto-archive values a member may choose (not `unknown`). */
export const SCOPED_THREAD_AUTO_ARCHIVE_CHOICES = ["1h", "24h", "3d", "1w"] as const;

/** A thread title is 1 to 100 characters (`THREAD_CREATED`). */
export const SCOPED_THREAD_TITLE_MAX = 100;
/** A post names at most five tags. */
export const SCOPED_THREAD_TAGS_MAX = 5;

export interface ScopedThreadLastMessage {
  createOperationId: string;
  authorAccountId: string;
  createdAtMs: number;
  /** The first line of the text, `null` for a message with none (a file, a GIF). */
  preview: string | null;
}

export interface ScopedThreadSummary {
  /** The settings record's id: what `scoped_update_thread` names. */
  threadId: string;
  /** The thread id its messages name: sending, paging, follow, hide and read use it. */
  anchor: string;
  channelId: string;
  creatorAccountId: string;
  createdAtMs: number;
  title: string;
  archived: boolean;
  locked: boolean;
  /** Hidden from everyone by a moderator; only a manager is sent such a thread. */
  hidden: boolean;
  /** Hidden by this reader on this device. */
  hiddenForMe: boolean;
  following: boolean;
  autoArchive: ScopedThreadAutoArchive;
  tags: number[];
  /** Started from the Threads list or as a forum post: its first message is its own anchor. */
  standalone: boolean;
  replyCount: number;
  lastActivityMs: number;
  lastMessage: ScopedThreadLastMessage | null;
  unread: number;
  /** The signed time of the newest thread message this device read, or null before any. */
  readAtMs: number | null;
  canManage: boolean;
}

/** One channel's sidebar thread rows and how many more its Threads list holds. */
export interface ScopedSidebarThreads {
  channelId: string;
  threads: ScopedThreadSummary[];
  more: number;
}

function parseLastMessage(value: unknown): ScopedThreadLastMessage {
  const last = record(value, "Scoped thread last message");
  exactKeys(
    last,
    ["createOperationId", "authorAccountId", "createdAtMs", "preview"],
    "Scoped thread last message",
  );
  assertScopedId(last.createOperationId, "last createOperationId");
  assertScopedId(last.authorAccountId, "last authorAccountId");
  assertSafeCount(last.createdAtMs, "last createdAtMs");
  if (last.preview !== null && typeof last.preview !== "string") {
    throw new BridgeValidationError("Scoped thread last message preview is invalid");
  }
  return {
    createOperationId: last.createOperationId,
    authorAccountId: last.authorAccountId,
    createdAtMs: last.createdAtMs,
    preview: last.preview as string | null,
  };
}

export function parseScopedThreadSummary(value: unknown): ScopedThreadSummary {
  const thread = record(value, "Scoped thread");
  exactKeys(
    thread,
    [
      "threadId",
      "anchor",
      "channelId",
      "creatorAccountId",
      "createdAtMs",
      "title",
      "archived",
      "locked",
      "hidden",
      "hiddenForMe",
      "following",
      "autoArchive",
      "tags",
      "standalone",
      "replyCount",
      "lastActivityMs",
      "lastMessage",
      "unread",
      "readAtMs",
      "canManage",
    ],
    "Scoped thread",
  );
  assertScopedId(thread.threadId, "threadId");
  assertScopedId(thread.anchor, "anchor");
  assertScopedId(thread.channelId, "channelId");
  assertScopedId(thread.creatorAccountId, "creatorAccountId");
  assertSafeCount(thread.createdAtMs, "createdAtMs");
  assertNonEmptyString(thread.title, "Scoped thread title");
  for (const field of ["archived", "locked", "hidden", "hiddenForMe", "following", "standalone", "canManage"] as const) {
    assertBoolean(thread[field], `Scoped thread ${field}`);
  }
  assertClosedValue(thread.autoArchive, SCOPED_THREAD_AUTO_ARCHIVES, "Scoped thread autoArchive");
  const tags = array(thread.tags, "Scoped thread tags").map((tag) => {
    assertSafeCount(tag, "Scoped thread tag", U16_MAX);
    return tag;
  });
  assertSafeCount(thread.replyCount, "Scoped thread replyCount");
  assertSafeCount(thread.lastActivityMs, "Scoped thread lastActivityMs");
  assertSafeCount(thread.unread, "Scoped thread unread");
  if (thread.readAtMs !== null) assertSafeCount(thread.readAtMs, "Scoped thread readAtMs");
  return {
    threadId: thread.threadId,
    anchor: thread.anchor,
    channelId: thread.channelId,
    creatorAccountId: thread.creatorAccountId,
    createdAtMs: thread.createdAtMs,
    title: thread.title,
    archived: thread.archived as boolean,
    locked: thread.locked as boolean,
    hidden: thread.hidden as boolean,
    hiddenForMe: thread.hiddenForMe as boolean,
    following: thread.following as boolean,
    autoArchive: thread.autoArchive,
    tags: tags as number[],
    standalone: thread.standalone as boolean,
    replyCount: thread.replyCount,
    lastActivityMs: thread.lastActivityMs,
    lastMessage: thread.lastMessage === null ? null : parseLastMessage(thread.lastMessage),
    unread: thread.unread,
    readAtMs: thread.readAtMs as number | null,
    canManage: thread.canManage as boolean,
  };
}

export function parseScopedThreadSummaries(value: unknown, field: string): ScopedThreadSummary[] {
  return array(value, field).map(parseScopedThreadSummary);
}

export function parseScopedSidebarThreads(value: unknown): ScopedSidebarThreads[] {
  return array(value, "Scoped sidebar threads").map((row) => {
    const entry = record(row, "Scoped sidebar threads row");
    exactKeys(entry, ["channelId", "threads", "more"], "Scoped sidebar threads row");
    assertScopedId(entry.channelId, "channelId");
    assertSafeCount(entry.more, "Scoped sidebar threads more");
    return {
      channelId: entry.channelId,
      threads: parseScopedThreadSummaries(entry.threads, "Scoped sidebar threads"),
      more: entry.more,
    };
  });
}
