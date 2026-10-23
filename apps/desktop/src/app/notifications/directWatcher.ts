import { readChatPreferences } from "../../features/groups/chatPreferences";
// New direct messages (plan slice T5). Each `conversation` invalidation names a friend whose
// conversation changed. The watcher loads that conversation's newest page into the conversation
// store -- also when the conversation is not on screen, which is what keeps the Messages entry's
// unread count and the taskbar badge current on every route -- tells the friend's new messages
// from what it saw before (`directMessages.ts`), asks the rules (`notificationDecision.ts`) and
// delivers. Do Not Disturb silences the delivery, not the load.

import type { InvalidationScope } from "../../bridge/stateEvents";
import { conversationKey } from "../../features/messages/conversationStore";
import { contactDisplayName, knownMemberNames } from "../../features/people/personName";
import { rememberBounded } from "./boundedMemory";
import { detectNewDirectMessages } from "./directMessages";
import { decideDirectMessage } from "./notificationDecision";
import { directNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

/** The conversations whose newest sequence is remembered at once. */
const MAX_WATCHED_CONVERSATIONS = 512;

export function createDirectWatcher(context: WatcherContext): Watcher {
  const { deps } = context;
  const seen = new Map<string, string>();

  async function evaluate(peerAccountId: string): Promise<void> {
    const friend = readReadyAccount(deps.canonical, context.accountId)?.contacts.find(
      (contact) => contact.accountId === peerAccountId,
    );
    if (friend?.state !== "accepted") return;
    await deps.refreshConversation(context.accountId, peerAccountId);
    const account = readReadyAccount(deps.canonical, context.accountId);
    const key = conversationKey(context.accountId, peerAccountId);
    const entry = deps.conversations.getState().entries[key];
    if (!context.active() || account === null || entry === undefined) return;
    const result = detectNewDirectMessages({
      seen: seen.get(peerAccountId),
      messages: entry.messages,
      readThroughSeq: entry.readThroughSeq,
      readThroughCreatedAtMs: entry.readThroughCreatedAtMs,
      startedAtMs: context.startedAtMs,
    });
    if (result.seen !== undefined) {
      rememberBounded(seen, peerAccountId, result.seen, MAX_WATCHED_CONVERSATIONS);
    }
    const newest = result.fresh[0];
    const contact = account.contacts.find((candidate) => candidate.accountId === peerAccountId);
    if (newest === undefined || contact === undefined) return;
    if (readChatPreferences(context.accountId).muted.includes(`dm:${peerAccountId}`)) return;
    const delivery = decideDirectMessage(context.preferences(), context.attention(), peerAccountId);
    if (delivery === null) return;
    context.deliver(delivery, {
      ...directNotice(deps.environment.copy(), {
        sender: contactDisplayName(contact, knownMemberNames(deps.queryStore.getState().entries)),
        text: newest.text,
        showContent: context.preferences().showContent,
      }),
      target: { kind: "direct", peerAccountId },
    });
  }

  return {
    scopes(scopes: readonly InvalidationScope[]) {
      for (const scope of scopes) {
        if (scope.kind !== "conversation") continue;
        const { peerAccountId } = scope;
        void context
          .coalesce(`direct:${peerAccountId}`, () => evaluate(peerAccountId))
          .catch(() => undefined);
      }
    },
    start() {
      return () => seen.clear();
    },
  };
}
