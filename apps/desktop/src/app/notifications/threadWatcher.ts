// New messages in threads (docs/design/threads.md). The backend publishes a `spaceThread` scope,
// in O(1), when a message of another account first arrives in a thread the reader follows, or
// when a message mentions the reader (by name or a role they hold) even in a thread they do not
// follow; `thread` is the anchor and `mention` says which. This watcher turns each one into a
// notice: the channel rules apply (a muted Space or channel, Do Not Disturb, a Space set to
// nothing, a locked chat, a blocked author, the window looking at that very thread), and the level
// "mentions" tells only of a mention. The words come from the thread's own summary (its last
// message, author and preview), one O(1) read; while the app is locked that read is refused and
// the notice is the content-free one the channel watcher uses. A mention also enters the inbox,
// as an item that clears against the thread's own read position.

import { chatLockIsLocked } from "../../features/chatLock/chatLockStore";
import { shownThread } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { SCOPED_SPACE_LIST_KEY, scopedMembersKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedAuthor, scopedBlockedAuthors, scopedMemberNames } from "../../features/scopedSpaces/scopedTimelineAdapter";
import { commandErrorCode } from "../../bridge/commandErrors";
import type { InvalidationScope } from "../../bridge/stateEvents";
import { rememberBounded } from "./boundedMemory";
import { inboxStore, recordInboxThreadRead } from "./inboxStore";
import { channelIsSilent, decideChannelMessage } from "./notificationDecision";
import { logSuppressed } from "./notificationGateLog";
import { notificationLevelsStore, spaceNotificationLevel } from "./notificationLevels";
import { isChannelMuted, isSpaceMuted } from "./notificationPreferences";
import { channelNotice, chatLockedNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

type ThreadScope = Extract<InvalidationScope, { kind: "spaceThread" }>;

/** The threads whose last told message is remembered at once. */
const MAX_WATCHED_THREADS = 512;

/** Whether a refusal is the app-lock's (the thread commands are refused while the app is locked). */
function refusedWhileLocked(error: unknown): boolean {
  return commandErrorCode(error).includes("locked");
}

export function createThreadWatcher(context: WatcherContext): Watcher {
  const { deps } = context;
  /** Threads a mention arrived in that no look has told of yet: looks at one thread are shared. */
  const mentioned = new Set<string>();
  /** The last message told of in each thread. */
  const told = new Map<string, string>();

  async function evaluate(scope: ThreadScope, key: string): Promise<void> {
    const { spaceId, channelId, thread } = scope;
    let mention = mentioned.delete(key);
    const preferences = context.preferences();
    if (isSpaceMuted(preferences, spaceId) || isChannelMuted(preferences, spaceId, channelId)) return;
    const level = spaceNotificationLevel(preferences, notificationLevelsStore.getState(), spaceId);
    if (level === "nothing" || (level === "mentions" && !mention)) {
      logSuppressed(mention ? "mention" : "channelMessage", `level_${level}`);
      return;
    }
    if (!deps.emit && channelIsSilent(preferences, { spaceId, channelId })) return;
    const attention = context.attention();
    // The window looking at this very thread: its panel marks it read, nothing to announce.
    const open = shownThread();
    if (attention.windowFocused && !attention.locked && open?.spaceId === spaceId && open.anchor === thread) {
      logSuppressed(mention ? "mention" : "channelMessage", "viewing");
      return;
    }
    const account = readReadyAccount(deps.canonical, context.accountId);
    if (account === null) return;
    const target = { kind: "channel" as const, spaceId, channelId, thread };
    const decide = () =>
      decideChannelMessage(preferences, { ...attention, open: null }, { spaceId, channelId }, mention, level);
    if (decide() === null && !deps.emit) return;

    // A locked chat, or an app that refuses the read, tells without content.
    let summary = null;
    let contentFree = chatLockIsLocked(`group:${spaceId}`);
    if (!contentFree) {
      try {
        summary = await deps.fetchThreadSummary(spaceId, channelId, thread);
      } catch (error) {
        if (!refusedWhileLocked(error)) return;
        contentFree = true;
      }
    }
    if (!context.active()) return;
    // A mention that arrived during the read is told of now, with what the read brought.
    if (mentioned.delete(key)) mention = true;
    const delivery = decide();
    const last = summary?.lastMessage ?? null;
    if (!contentFree && (summary === null || last === null)) return;
    if (last !== null && (last.authorAccountId === context.accountId || scopedBlockedAuthors(account.contacts).has(last.authorAccountId))) return;

    if (contentFree) {
      context.deliver(
        context.messageDelivery(delivery, deps.environment.now(), null, target),
        { ...chatLockedNotice(deps.environment.copy(), target, deps.environment.chatLockCopy?.()), target },
      );
      return;
    }
    if (summary === null || last === null) return;
    // The look that follows a shared one finds the same message: it is told once.
    if (!mention && told.get(key) === last.createOperationId) return;
    rememberBounded(told, key, last.createOperationId, MAX_WATCHED_THREADS);
    const entries = deps.queryStore.getState().entries;
    const members = entries[scopedMembersKey(spaceId)];
    const list = entries[SCOPED_SPACE_LIST_KEY];
    const spaceName =
      list?.kind === "spaceList" ? (list.spaces.find((candidate) => candidate.spaceId === spaceId)?.name ?? null) : null;
    const author = scopedAuthor(last.authorAccountId, {
      localAccountId: context.accountId,
      localName: account.displayName,
      youLabel: "",
      contacts: account.contacts,
      memberNames: scopedMemberNames(members?.kind === "members" ? members.members : []),
    });
    context.deliver(
      context.messageDelivery(delivery, last.createdAtMs, null, target),
      {
        ...channelNotice(deps.environment.copy(), {
          spaceName,
          channelName: summary.title,
          sender: author.kind === "id" ? null : author.name,
          text: last.preview ?? "",
          mention,
          showContent: preferences.showContent,
        }),
        target,
      },
      // Only a mention is kept in the inbox; a followed thread's message is a notice alone.
      mention
        ? {
            id: `thread:${spaceId}:${thread}:${last.createOperationId}`,
            kind: "mention",
            at: last.createdAtMs,
            actor: author.kind === "id" ? "" : author.name,
            context: summary.title,
            source: {
              type: "thread",
              space: spaceId,
              channel: channelId,
              thread,
              message: last.createOperationId,
              createdAt: last.createdAtMs,
            },
            ext: { actorId: last.authorAccountId },
          }
        : undefined,
    );
  }

  /** The thread mentions still in the inbox learn where their thread's read position stands. */
  function reconcileOpenMentions(): void {
    const seen = new Set<string>();
    for (const item of inboxStore.getState().document.items) {
      const source = item.source;
      if (item.outcome || source.type !== "thread") continue;
      const key = `${source.space}/${source.channel}/${source.thread}`;
      if (seen.has(key)) continue;
      seen.add(key);
      void deps.fetchThreadSummary(source.space, source.channel, source.thread).then(
        (summary) => {
          if (context.active() && summary !== null) {
            recordInboxThreadRead(context.accountId, source.space, source.thread, summary.readAtMs);
          }
        },
        () => undefined,
      );
    }
  }

  return {
    scopes(scopes: readonly InvalidationScope[]) {
      for (const scope of scopes) {
        if (scope.kind !== "spaceThread") continue;
        const key = `${scope.spaceId}/${scope.thread}`;
        if (scope.mention === true) mentioned.add(key);
        void context.coalesce(`thread:${key}`, () => evaluate(scope, key)).catch(() => undefined);
      }
    },
    start() {
      // The inbox loads after the run starts: look once it has had the time to.
      const timer = setTimeout(() => {
        if (context.active()) reconcileOpenMentions();
      }, 5_000);
      return () => clearTimeout(timer);
    },
  };
}
