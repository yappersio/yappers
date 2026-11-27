// Pure helpers for threads and forum channels (docs/design/threads.md): the Threads list's tabs,
// the forum's sort and tag filter, a thread title from a message, relative times, what the reader
// may do with a thread, and the keys a thread's own composer state is kept under.

import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { SCOPED_THREAD_TITLE_MAX } from "../../../bridge/scopedThreadDto";

/** The Threads list: archived threads apart from the live ones, latest activity first. */
export interface ThreadTabs {
  active: ScopedThreadSummary[];
  archived: ScopedThreadSummary[];
}

function byActivity(a: ScopedThreadSummary, b: ScopedThreadSummary): number {
  return b.lastActivityMs - a.lastActivityMs;
}

/**
 * The threads this reader lists: the ones it hid for itself are dropped. A thread a moderator hid
 * is only ever sent to a manager, and stays in (shown dimmed, with Unhide).
 */
export function listedThreads(threads: readonly ScopedThreadSummary[]): ScopedThreadSummary[] {
  return threads.filter((thread) => !thread.hiddenForMe);
}

/** Splits `threads` into the Active and Archived tabs. */
export function splitThreads(threads: readonly ScopedThreadSummary[]): ThreadTabs {
  const listed = listedThreads(threads);
  return {
    active: listed.filter((thread) => !thread.archived).sort(byActivity),
    archived: listed.filter((thread) => thread.archived).sort(byActivity),
  };
}

export type ForumSort = "activity" | "created";

/** A forum's posts in the order asked: latest activity or newest creation first. */
export function sortForumPosts(
  posts: readonly ScopedThreadSummary[],
  sort: ForumSort,
): ScopedThreadSummary[] {
  const key = (post: ScopedThreadSummary) => (sort === "activity" ? post.lastActivityMs : post.createdAtMs);
  return [...posts].sort((a, b) => key(b) - key(a));
}

/** The posts carrying `tagId`; every post for `null`. */
export function filterForumPosts(
  posts: readonly ScopedThreadSummary[],
  tagId: number | null,
): ScopedThreadSummary[] {
  return tagId === null ? [...posts] : posts.filter((post) => post.tags.includes(tagId));
}

/** The forum's posts as its list shows them: the reader's own hides dropped, filtered, sorted. */
export function forumListView(
  threads: readonly ScopedThreadSummary[],
  sort: ForumSort,
  tagId: number | null,
): ScopedThreadSummary[] {
  return sortForumPosts(filterForumPosts(listedThreads(threads), tagId), sort);
}

/**
 * A thread's starting title from the message it is made on: its first non-blank line, at most 100
 * characters (code points, so an emoji is never cut in half).
 */
export function defaultThreadTitle(text: string | null): string {
  const line = (text ?? "").split(/\r?\n/u).find((candidate) => candidate.trim().length > 0) ?? "";
  return [...line.trim()].slice(0, SCOPED_THREAD_TITLE_MAX).join("");
}

/** Whether `title` can name a thread: something besides blanks, at most 100 characters. */
export function validThreadTitle(title: string): boolean {
  const trimmed = title.trim();
  return trimmed.length > 0 && [...trimmed].length <= SCOPED_THREAD_TITLE_MAX;
}

export type ThreadAgo = { kind: "now" } | { kind: "ago"; count: number; unit: "m" | "h" | "d" };

/** How long before `nowMs` something happened, in the coarsest whole unit (minutes, hours, days). */
export function threadAgo(thenMs: number, nowMs: number): ThreadAgo {
  const minutes = Math.floor(Math.max(0, nowMs - thenMs) / 60_000);
  if (minutes < 1) return { kind: "now" };
  if (minutes < 60) return { kind: "ago", count: minutes, unit: "m" };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { kind: "ago", count: hours, unit: "h" };
  return { kind: "ago", count: Math.floor(hours / 24), unit: "d" };
}

/** What a reader may do with one thread. */
export interface ThreadAbilities {
  /** Rename. */
  rename: boolean;
  /** Archive or unarchive. */
  archive: boolean;
  /** Lock or unlock. */
  lock: boolean;
  /** Hide for everyone, or unhide. */
  hide: boolean;
  /** Write in it: not archived, not locked unless the reader manages it, and `send_in_threads`. */
  reply: boolean;
}

/**
 * The creator and a manager (`canManage`) rename and archive; only a manager locks and hides.
 * `sendInThreads` is the reader's `send_in_threads` in the channel.
 */
export function threadAbilities(
  thread: ScopedThreadSummary,
  localAccountId: string,
  sendInThreads: boolean,
): ThreadAbilities {
  const owner = thread.creatorAccountId === localAccountId || thread.canManage;
  return {
    rename: owner,
    archive: owner,
    lock: thread.canManage,
    hide: thread.canManage,
    reply: sendInThreads && !thread.archived && (!thread.locked || thread.canManage),
  };
}

/** Why a thread has no composer, for the notice that stands in for it; null while it has one. */
export function threadClosedReason(
  thread: ScopedThreadSummary,
  abilities: ThreadAbilities,
): "archived" | "locked" | "noAccess" | null {
  if (abilities.reply) return null;
  if (thread.archived) return "archived";
  if (thread.locked) return "locked";
  return "noAccess";
}

/** One entry of a thread's menu. */
export type ThreadMenuAction =
  | "rename"
  | "archive"
  | "unarchive"
  | "autoArchive"
  | "lock"
  | "unlock"
  | "hide"
  | "unhide"
  | "hideForMe";

/**
 * The entries of a thread's menu, in order: Rename, Archive or Unarchive and the Auto-archive
 * choice for the creator and managers, Lock or Unlock and Hide or Unhide for managers, then Hide for me for everyone.
 */
export function threadMenuPlan(thread: ScopedThreadSummary, abilities: ThreadAbilities): ThreadMenuAction[] {
  const plan: ThreadMenuAction[] = [];
  if (abilities.rename) plan.push("rename");
  if (abilities.archive) plan.push(thread.archived ? "unarchive" : "archive", "autoArchive");
  if (abilities.lock) plan.push(thread.locked ? "unlock" : "lock");
  if (abilities.hide) plan.push(thread.hidden ? "unhide" : "hide");
  plan.push("hideForMe");
  return plan;
}

/** Hiding a thread takes it away from everyone, so it asks first; unhiding does not. */
export function threadMenuAsksFirst(action: ThreadMenuAction): boolean {
  return action === "hide";
}

/**
 * The key a thread's composer keeps its draft and reply under: one per thread, apart from the
 * channel's own (a channel id is 64 hex characters, so the separator cannot occur in either part).
 */
export function threadScopeId(channelId: string, anchor: string): string {
  return `${channelId}.${anchor}`;
}

/** A channel's thread rows in the sidebar, by channel. */
export function sidebarThreadsByChannel<T extends { channelId: string }>(
  rows: readonly T[],
): ReadonlyMap<string, T> {
  return new Map(rows.map((row) => [row.channelId, row]));
}
