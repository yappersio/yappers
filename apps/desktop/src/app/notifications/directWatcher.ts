import { invitePreviewSessions } from "../../features/messageBody/invitePreviewSession";
import { findSpaceLinkAtoms } from "../../features/messageBody/spaceLinks";
import { detectSpaceInviteLinkMessage } from "../../features/messages/messagePresentation";
import { inviteFingerprint } from "./inboxInvites";
import { readChatPreferences } from "../../features/groups/chatPreferences";
// New direct messages (plan slice T5). Each `conversation` invalidation names a friend whose
// conversation changed. The watcher loads that conversation's newest page into the conversation
// store -- also when the conversation is not on screen, which is what keeps the Messages entry's
// unread count and the taskbar badge current on every route -- tells the friend's new messages
// from what it saw before (`directMessages.ts`), asks the rules (`notificationDecision.ts`) and
// delivers. Do Not Disturb silences the delivery, not the load. A `full` invalidation names no
// conversation, so once a run of them is over the watcher looks at each conversation it already
// watches, a few at a time and the newest first; what was read or told before is not told again.
// A reader who has the conversation open at old history keeps that place: the newest page is then
// read beside the store.

import type { InvalidationScope } from "../../bridge/stateEvents";
import { conversationKey } from "../../features/messages/conversationStore";
import { CatchUpQueue, CoalescingTimer } from "../../features/messages/catchUpQueue";
import { contactKnownName, knownMemberNames } from "../../features/people/personName";
import { rememberBounded } from "./boundedMemory";
import { logSuppressed } from "./notificationGateLog";
import { isChatMutedTimed } from "./notificationPreferences";
import { detectNewDirectMessages } from "./directMessages";
import { decideDirectMessage } from "./notificationDecision";
import { chatLockedNotice, directNotice } from "./notificationText";
import { chatLockIsLocked } from "../../features/chatLock/chatLockStore";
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
    const newestPage = entry.window.mode === "archive" ? await deps.fetchDirectMessages(peerAccountId) : entry;
    if (!context.active()) return;
    const result = detectNewDirectMessages({
      seen: seen.get(peerAccountId),
      messages: newestPage.messages,
      readThroughSeq: newestPage.readThroughSeq,
      readThroughCreatedAtMs: newestPage.readThroughCreatedAtMs,
      startedAtMs: context.startedAtMs,
    });
    if (result.seen !== undefined) {
      rememberBounded(seen, peerAccountId, result.seen, MAX_WATCHED_CONVERSATIONS);
    }
    if (result.alreadyRead) logSuppressed("directMessage", "already_read");
    const newest = result.fresh[0];
    const contact = account.contacts.find((candidate) => candidate.accountId === peerAccountId);
    if (newest === undefined || contact === undefined) return;
    const chatKey = `dm:${peerAccountId}` as const;
    if (
      readChatPreferences(context.accountId).muted.includes(chatKey) ||
      isChatMutedTimed(context.preferences(), chatKey)
    ) {
      logSuppressed("directMessage", "chat_muted");
      return;
    }
    const delivery = decideDirectMessage(context.preferences(), context.attention(), peerAccountId);
    if (delivery === null && !deps.emit) return;
    const copy = deps.environment.copy();
    const names = knownMemberNames(deps.queryStore.getState().entries);
    const actor = contactKnownName(contact, names);
    for (const fresh of deps.emit ? [...result.fresh].reverse() : [newest]) {
      const atom = findSpaceLinkAtoms(fresh.text)[0];
      const invite = atom
        ? detectSpaceInviteLinkMessage(fresh.text.slice(atom.start, atom.end))
        : null;
      if (fresh !== newest && !invite && !fresh.replyTo?.mentionsReader) continue;
      const id = `direct:${peerAccountId}:${fresh.archiveSeq}`;
      context.deliver(
        fresh === newest
          ? context.messageDelivery(delivery, fresh.createdAtMs, fresh.admittedAtMs, {
              kind: "direct",
              peerAccountId,
            })
          : { toast: false, sound: null },
        {
          ...directNotice(copy, {
            sender: actor || copy.unknownActor,
            text: fresh.text,
            showContent: context.preferences().showContent,
          }),
          ...(chatLockIsLocked(chatKey)
            ? {
                ...chatLockedNotice(
                  copy,
                  { kind: "direct", peerAccountId },
                  deps.environment.chatLockCopy?.(),
                ),
              }
            : {}),
          target: { kind: "direct", peerAccountId },
        },
        {
          id,
          kind: invite ? "spaceInvite" : fresh.replyTo?.mentionsReader ? "reply" : "directMessage",
          at: fresh.createdAtMs,
          actor,
          context: "",
          source: invite
            ? {
                type: "invite",
                peer: peerAccountId,
                space: null,
                sequence: fresh.archiveSeq,
                createdAt: fresh.createdAtMs,
                delivery: fresh.deliveryId,
              }
            : {
                type: "direct",
                peer: peerAccountId,
                sequence: fresh.archiveSeq,
                createdAt: fresh.createdAtMs,
                delivery: fresh.deliveryId,
              },
          ext: {},
        },
      );
      if (invite && deps.emit && deps.enrichInvite) {
        const session = invitePreviewSessions.getSnapshot();
        void Promise.all([
          inviteFingerprint(invite.link).catch(() => null),
          session?.accountId === context.accountId
            ? session.cache.load(invite.link).catch(() => null)
            : Promise.resolve(null),
        ]).then(([linkHash, preview]) => {
          if (context.active())
            deps.enrichInvite?.(id, {
              ...(linkHash ? { linkHash } : {}),
              ...(preview?.spaceId ? { space: preview.spaceId } : {}),
            });
        });
      }
    }
  }

  /** One look at a conversation, shared with the look an event of its own asks for. */
  function look(peerAccountId: string): Promise<void> {
    return context
      .coalesce(`direct:${peerAccountId}`, () => evaluate(peerAccountId))
      .catch(() => undefined);
  }

  /** The conversations to look at again after a full invalidation: friends already watched. */
  function watched(): string[] {
    const entries = deps.conversations.getState().entries;
    const contacts = readReadyAccount(deps.canonical, context.accountId)?.contacts ?? [];
    return contacts
      .filter(
        (contact) =>
          contact.state === "accepted" &&
          (seen.has(contact.accountId) ||
            entries[conversationKey(context.accountId, contact.accountId)] !== undefined),
      )
      .map((contact) => contact.accountId)
      .slice(0, MAX_WATCHED_CONVERSATIONS);
  }

  // The conversation with the newest loaded message goes first.
  const catchUp = new CatchUpQueue(
    look,
    (peerAccountId) =>
      deps.conversations.getState().entries[conversationKey(context.accountId, peerAccountId)]
        ?.messages[0]?.createdAtMs ?? 0,
  );
  const gather = new CoalescingTimer(() => catchUp.add(watched()));

  return {
    scopes(scopes: readonly InvalidationScope[]) {
      for (const scope of scopes) {
        if (scope.kind === "conversation") void look(scope.peerAccountId);
      }
    },
    full() {
      gather.poke();
    },
    start() {
      catchUp.setOpen(true);
      return () => {
        gather.cancel();
        catchUp.setOpen(false);
        seen.clear();
      };
    },
  };
}
