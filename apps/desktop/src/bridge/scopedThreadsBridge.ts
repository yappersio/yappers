import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: threads and forum channels (docs/design/threads.md).
// Mirrors the `scoped_*` thread commands registered from
// `src-tauri/src/scoped_commands.rs` (state methods in
// `src-tauri/src/state/scoped_threads.rs`): a channel's thread list, the
// sidebar's thread rows, a thread's message pages, starting and changing a
// thread or a forum post, a forum's tags, and this device's own follow,
// hidden-for-me and read state of a thread.
//
// `threadId` is a thread's settings record (what `scopedUpdateThread` names);
// `anchor` is the thread id its messages name (sending, paging, follow, hide
// and read). Both are 64-character hex ids, like every scoped id.

import { invoke } from "@tauri-apps/api/core";

import { parseScopedMessagePageResponse, type ScopedMessagePageResponse } from "./scopedMessagesBridge";
import {
  parseScopedSidebarThreads,
  parseScopedThreadSummaries,
  parseScopedThreadSummary,
  SCOPED_THREAD_AUTO_ARCHIVE_CHOICES,
  SCOPED_THREAD_TAGS_MAX,
  SCOPED_THREAD_TITLE_MAX,
  type ScopedSidebarThreads,
  type ScopedThreadAutoArchive,
  type ScopedThreadSummary,
} from "./scopedThreadDto";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertOptionalScopedCursor,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  U16_MAX,
  type ScopedOperationResponse,
} from "./scopedValidation";

export type { ScopedOperationResponse };

/** A forum tag: a stable id (a new tag takes the highest id plus one), a name and at most one emoji. */
export interface ScopedForumTag {
  id: number;
  name: string;
  emoji: string | null;
}

export interface ScopedForumTags {
  tags: ScopedForumTag[];
  /** A post must carry at least one tag. */
  requireTag: boolean;
}

/** A forum keeps at most 20 tags, each name at most 20 characters. */
export const SCOPED_FORUM_TAGS_MAX = 20;
export const SCOPED_FORUM_TAG_NAME_MAX = 20;

export interface ScopedThreadStarted {
  threadId: string;
  anchor: string;
}

/** What `scopedUpdateThread` changes; an absent field stays as it is. */
export interface ScopedThreadUpdate {
  title?: string;
  archived?: boolean;
  locked?: boolean;
  hidden?: boolean;
  autoArchive?: Exclude<ScopedThreadAutoArchive, "unknown">;
  tags?: number[];
}

function assertThreadTitle(title: unknown): asserts title is string {
  if (typeof title !== "string" || title.trim().length === 0 || [...title].length > SCOPED_THREAD_TITLE_MAX) {
    throw new BridgeValidationError("Thread title is invalid");
  }
}

function assertTags(tags: readonly number[]): void {
  if (tags.length > SCOPED_THREAD_TAGS_MAX) throw new BridgeValidationError("Thread tags are invalid");
  for (const tag of tags) assertSafeCount(tag, "Thread tag", U16_MAX);
}

/** A channel's threads, latest activity first, archived ones included. */
export async function scopedChannelThreads(
  spaceId: string,
  channelId: string,
): Promise<ScopedThreadSummary[]> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_channel_threads", { spaceId, channelId }).then((value) =>
    parseScopedThreadSummaries(value, "Scoped channel threads"),
  );
}

/** One thread's summary (last message, author, read position), or null when it is gone. */
export async function scopedThreadSummary(
  spaceId: string,
  channelId: string,
  anchor: string,
): Promise<ScopedThreadSummary | null> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(anchor, "anchor");
  const value = await invoke<unknown>("scoped_thread_summary", { spaceId, channelId, anchor });
  return value === null ? null : parseScopedThreadSummary(value);
}

/** The sidebar's thread rows of a Space, one entry per channel that has threads. */
export async function scopedSidebarThreads(spaceId: string): Promise<ScopedSidebarThreads[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_sidebar_threads", { spaceId }).then(parseScopedSidebarThreads);
}

/** One page of a thread's messages, newest first, as a channel page reads. */
export async function scopedThreadMessages(
  spaceId: string,
  channelId: string,
  anchor: string,
  before: string | null,
  limit: number,
): Promise<ScopedMessagePageResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(anchor, "anchor");
  assertOptionalScopedCursor(before, "before");
  return invoke<unknown>("scoped_thread_messages", {
    spaceId,
    channelId,
    anchor,
    ...(before === null ? {} : { before }),
    limit,
  }).then(parseScopedMessagePageResponse);
}

/** Starts a thread on a message; resolves with its id. */
export async function scopedCreateThread(
  spaceId: string,
  channelId: string,
  anchor: string,
  title: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(anchor, "anchor");
  assertThreadTitle(title);
  return invoke<unknown>("scoped_create_thread", { spaceId, channelId, anchor, title }).then(
    parseScopedOperationResponse,
  );
}

/** A standalone thread from the Threads list, or a forum post: a title, a first message and tags. */
export async function scopedStartThread(
  spaceId: string,
  channelId: string,
  title: string,
  text: string,
  tags: readonly number[] = [],
): Promise<ScopedThreadStarted> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertThreadTitle(title);
  if (text.trim().length === 0) throw new BridgeValidationError("Thread text is invalid");
  assertTags(tags);
  const value = await invoke<unknown>("scoped_start_thread", {
    spaceId,
    channelId,
    title,
    text,
    ...(tags.length === 0 ? {} : { tags: [...tags] }),
  });
  const started = record(value, "Scoped thread started response");
  exactKeys(started, ["threadId", "anchor"], "Scoped thread started response");
  assertScopedId(started.threadId, "threadId");
  assertScopedId(started.anchor, "anchor");
  return { threadId: started.threadId, anchor: started.anchor };
}

/** Changes a thread's settings. Rename, archive and auto-archive: its creator or a manager; lock and hide: a manager. */
export async function scopedUpdateThread(
  spaceId: string,
  channelId: string,
  threadId: string,
  update: ScopedThreadUpdate,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(threadId, "threadId");
  if (update.title !== undefined) assertThreadTitle(update.title);
  for (const flag of [update.archived, update.locked, update.hidden]) {
    if (flag !== undefined) assertBoolean(flag, "Thread update flag");
  }
  if (update.autoArchive !== undefined) {
    assertClosedValue(update.autoArchive, SCOPED_THREAD_AUTO_ARCHIVE_CHOICES, "autoArchive");
  }
  if (update.tags !== undefined) assertTags(update.tags);
  return invoke<unknown>("scoped_update_thread", { spaceId, channelId, threadId, update }).then(
    parseScopedOperationResponse,
  );
}

function parseForumTags(value: unknown): ScopedForumTags {
  const response = record(value, "Scoped forum tags");
  exactKeys(response, ["tags", "requireTag"], "Scoped forum tags");
  assertBoolean(response.requireTag, "requireTag");
  const tags = array(response.tags, "Scoped forum tags").map((entry) => {
    const tag = record(entry, "Scoped forum tag");
    exactKeys(tag, ["id", "name", "emoji"], "Scoped forum tag");
    assertSafeCount(tag.id, "Forum tag id", U16_MAX);
    if (typeof tag.name !== "string" || tag.name.length === 0) {
      throw new BridgeValidationError("Forum tag name is invalid");
    }
    if (tag.emoji !== null && typeof tag.emoji !== "string") {
      throw new BridgeValidationError("Forum tag emoji is invalid");
    }
    return { id: tag.id, name: tag.name, emoji: tag.emoji as string | null };
  });
  return { tags, requireTag: response.requireTag };
}

/** A forum channel's tags and whether a post must carry one. */
export async function scopedForumTags(spaceId: string, channelId: string): Promise<ScopedForumTags> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_forum_tags", { spaceId, channelId }).then(parseForumTags);
}

/** Replaces a forum's tag list (`manage_channels`). */
export async function scopedSetForumTags(
  spaceId: string,
  channelId: string,
  tags: ScopedForumTags,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  if (tags.tags.length > SCOPED_FORUM_TAGS_MAX) throw new BridgeValidationError("Forum tags are invalid");
  for (const tag of tags.tags) {
    assertSafeCount(tag.id, "Forum tag id", U16_MAX);
    if (tag.name.trim().length === 0 || [...tag.name].length > SCOPED_FORUM_TAG_NAME_MAX) {
      throw new BridgeValidationError("Forum tag name is invalid");
    }
  }
  assertBoolean(tags.requireTag, "requireTag");
  return invoke<unknown>("scoped_set_forum_tags", { spaceId, channelId, tags }).then(
    parseScopedOperationResponse,
  );
}

/** Join (`following`) or Leave a thread, on this device. */
export async function scopedSetThreadFollowing(
  spaceId: string,
  anchor: string,
  following: boolean,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(anchor, "anchor");
  assertBoolean(following, "following");
  await invoke<unknown>("scoped_set_thread_following", { spaceId, anchor, following });
}

/** Hides a thread for this reader only, on this device. */
export async function scopedSetThreadHiddenForMe(
  spaceId: string,
  anchor: string,
  hidden: boolean,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(anchor, "anchor");
  assertBoolean(hidden, "hidden");
  await invoke<unknown>("scoped_set_thread_hidden_for_me", { spaceId, anchor, hidden });
}

/** Marks a thread read up to its newest message. */
export async function scopedMarkThreadRead(
  spaceId: string,
  channelId: string,
  anchor: string,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(anchor, "anchor");
  await invoke<unknown>("scoped_mark_thread_read", { spaceId, channelId, anchor });
}
