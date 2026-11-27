// New messages in the threads the reader follows (docs/design/threads.md). A thread's messages
// are channel content, so each `spaceChannel` invalidation may mean one; the channel watcher never
// sees them (the main timeline drops them). This watcher reads the Space's sidebar threads (each
// active thread with its `following` flag and `unread` count, which rises with every message of
// someone else) and tells a followed thread whose unread count rose since the last look. The first
// look of a Space only learns the counts. The notice names the thread, the author and the start of
// the last message, which the channel's thread list carries. The rules are the channels': a muted
// Space or channel, Do Not Disturb, a Space set to nothing or to mentions, a locked chat and the
// window looking at that very thread (the thread panel) are all silent.

import { chatLockIsLocked } from "../../features/chatLock/chatLockStore";
import { shownThread } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { scopedAuthor, scopedBlockedAuthors, scopedMemberNames } from "../../features/scopedSpaces/scopedTimelineAdapter";
import { SCOPED_SPACE_LIST_KEY, scopedMembersKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type { InvalidationScope } from "../../bridge/stateEvents";
import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import { rememberBounded } from "./boundedMemory";
import { logSuppressed } from "./notificationGateLog";
import { channelIsSilent, decideChannelMessage } from "./notificationDecision";
import { notificationLevelsStore, spaceNotificationLevel } from "./notificationLevels";
import { isChannelMuted, isSpaceMuted } from "./notificationPreferences";
import { channelNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

/** Threads whose last unread count is remembered at once. */
const MAX_WATCHED_THREADS = 1_024;
/** The least gap between two looks at one Space: messages arrive in bursts. */
const LOOK_GAP_MS = 1_000;

/** The followed threads whose unread count rose from `before` (pure); learns every count. */
export function risenFollowedThreads(
  before: ReadonlyMap<string, number>,
  rows: readonly { channelId: string; threads: readonly ScopedThreadSummary[] }[],
  firstLook: boolean,
): { risen: ScopedThreadSummary[]; counts: Map<string, number> } {
  const risen: ScopedThreadSummary[] = [];
  const counts = new Map<string, number>();
  for (const row of rows) {
    for (const thread of row.threads) {
      counts.set(thread.anchor, thread.unread);
      if (firstLook || !thread.following || thread.archived || thread.hidden || thread.hiddenForMe) continue;
      if (thread.unread > (before.get(thread.anchor) ?? 0)) risen.push(thread);
    }
  }
  return { risen, counts };
}

export function createThreadWatcher(context: WatcherContext): Watcher {
  const { deps } = context;
  const unread = new Map<string, number>();
  const looked = new Set<string>();
  const lastLook = new Map<string, number>();
  const trailing = new Map<string, ReturnType<typeof setTimeout>>();

  async function evaluate(spaceId: string): Promise<void> {
    if (isSpaceMuted(context.preferences(), spaceId)) return;
    const level = spaceNotificationLevel(context.preferences(), notificationLevelsStore.getState(), spaceId);
    const rows = await deps.fetchSidebarThreads(spaceId);
    if (!context.active()) return;
    const firstLook = !looked.has(spaceId);
    looked.add(spaceId);
    const { risen, counts } = risenFollowedThreads(unread, rows, firstLook);
    for (const [anchor, count] of counts) rememberBounded(unread, anchor, count, MAX_WATCHED_THREADS);
    if (risen.length === 0) return;
    // A Space set to nothing or to mentions tells of no thread message: none says it mentions.
    if (level !== "all") {
      logSuppressed("channelMessage", `level_${level}`);
      return;
    }
    if (chatLockIsLocked(`group:${spaceId}`)) return;
    const account = readReadyAccount(deps.canonical, context.accountId);
    if (account === null) return;
    const attention = context.attention();
    for (const thread of risen) {
      const { channelId } = thread;
      if (isChannelMuted(context.preferences(), spaceId, channelId) || channelIsSilent(context.preferences(), { spaceId, channelId })) {
        continue;
      }
      // The window looking at this very thread: its panel marks it read, nothing to announce.
      const open = shownThread();
      if (attention.windowFocused && !attention.locked && open?.spaceId === spaceId && open.anchor === thread.anchor) {
        logSuppressed("channelMessage", "viewing");
        continue;
      }
      const threads = await deps.fetchChannelThreads(spaceId, channelId);
      if (!context.active()) return;
      const last = threads.find((candidate) => candidate.anchor === thread.anchor)?.lastMessage ?? null;
      if (last === null || last.authorAccountId === context.accountId) continue;
      if (scopedBlockedAuthors(account.contacts).has(last.authorAccountId)) continue;
      // Only the channel's own open view is ignored by the shared rules; this thread was handled above.
      const delivery = decideChannelMessage(
        context.preferences(),
        { ...attention, open: null },
        { spaceId, channelId },
        false,
        level,
      );
      const spaces = deps.queryStore.getState().entries;
      const members = spaces[scopedMembersKey(spaceId)];
      const author = scopedAuthor(last.authorAccountId, {
        localAccountId: context.accountId,
        localName: account.displayName,
        youLabel: "",
        contacts: account.contacts,
        memberNames: scopedMemberNames(members?.kind === "members" ? members.members : []),
      });
      const list = spaces[SCOPED_SPACE_LIST_KEY];
      const space = list?.kind === "spaceList" ? (list.spaces.find((candidate) => candidate.spaceId === spaceId)?.name ?? null) : null;
      context.deliver(
        context.messageDelivery(delivery, last.createdAtMs, null, {
          kind: "channel",
          spaceId,
          channelId,
          thread: thread.anchor,
        }),
        {
          ...channelNotice(deps.environment.copy(), {
            spaceName: space,
            channelName: thread.title,
            sender: author.kind === "id" ? null : author.name,
            text: last.preview ?? "",
            mention: false,
            showContent: context.preferences().showContent,
          }),
          target: { kind: "channel", spaceId, channelId, thread: thread.anchor },
        },
      );
    }
  }

  function look(spaceId: string): void {
    const now = Date.now();
    const last = lastLook.get(spaceId);
    if (last !== undefined && now - last < LOOK_GAP_MS) {
      if (!trailing.has(spaceId)) {
        trailing.set(
          spaceId,
          setTimeout(() => {
            trailing.delete(spaceId);
            if (context.active()) look(spaceId);
          }, LOOK_GAP_MS - (now - last)),
        );
      }
      return;
    }
    lastLook.set(spaceId, now);
    void context.coalesce(`threads:${spaceId}`, () => evaluate(spaceId)).catch(() => undefined);
  }

  return {
    scopes(scopes: readonly InvalidationScope[]) {
      for (const scope of scopes) {
        if (scope.kind === "spaceChannel") look(scope.spaceId);
      }
    },
    start() {
      return () => {
        for (const timer of trailing.values()) clearTimeout(timer);
        trailing.clear();
        lastLook.clear();
        unread.clear();
        looked.clear();
      };
    },
  };
}
