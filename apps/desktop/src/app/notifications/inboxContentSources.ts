import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import { conversationStore } from "../../features/messages/conversationStore";
import { dmCallLogStore } from "../../features/messages/calls/dmCallLogStore";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { screenShareStore } from "../../features/screenShare/screenShareStore";
import { updateStore } from "../../features/updates/updateStore";
import * as diff from "./inboxSourceDiffs";
import type { InboxSourceContacts, InboxSourceContext } from "./inboxSourceContext";
/** Message receipts, file transitions, calls, sharing and application updates. */
export function createInboxContentSources(
  context: InboxSourceContext,
  contacts: () => InboxSourceContacts,
) {
  const { accountId, changed, emit, allowed } = context;
  const reactions = new Map<string, readonly ScopedReaction[]>();
  const downloads = new Map<string, string>();
  const watchedCalls = new Set<string>();
  const directRead: Record<string, { sequence: string | null; createdAt: number | null }> = {};
  const returnedCalls: Record<string, number> = {};
  let sharesSeen: Set<string> | null = null,
    lastUpdate: string | null = null;

  function reactionNews(key: string, after: readonly ScopedReaction[], route: string) {
    if (!allowed("reaction")) return;
    for (const event of diff.diffReactions(reactions.get(key), after, key, route, Date.now()))
      emit(event);
    reactions.set(key, after);
    if (reactions.size > 1000) reactions.delete(reactions.keys().next().value!);
  }

  function downloadNews(key: string, state: string, bytes: number, route: string) {
    if (!allowed("downloadComplete")) return;
    for (const event of diff.diffDownload(
      downloads.get(key),
      state,
      bytes,
      key,
      route,
      Date.now(),
    )) {
      emit(event);
    }
    downloads.set(key, state);
    if (downloads.size > 1000) downloads.delete(downloads.keys().next().value!);
  }

  function readChannelMessages(
    entry: Extract<ScopedQueryEntry, { kind: "messages" }>,
    now: number,
  ) {
    if (!diff.changedSource(changed, entry.messages)) return;

    const route = `/spaces/${entry.spaceId}/channels/${entry.channelId}`;
    for (const message of entry.messages) {
      if (message.authorAccountId === accountId) {
        reactionNews(
          `channel:${entry.spaceId}:${message.createOperationId}`,
          message.reactions,
          route,
        );
      } else if (message.content.kind === "available") {
        for (const file of message.content.attachments) {
          downloadNews(file.originOperationId, file.state, file.plaintextBytes, route);
        }
      }
    }
  }

  function readConversationSource() {
    const conversations = conversationStore.getState();
    if (conversations.accountId === accountId) {
      for (const [key, entry] of Object.entries(conversations.entries)) {
        if (!diff.changedSource(changed, entry)) continue;
        const peer = key.slice(accountId.length + 1);
        directRead[peer] = {
          sequence: entry.readThroughSeq,
          createdAt: entry.readThroughCreatedAtMs,
        };
        if (!diff.changedSource(changed, entry.messages)) continue;
        for (const message of entry.messages) {
          if (message.direction === "outgoing")
            reactionNews(
              `direct:${peer}:${message.deliveryId}`,
              message.reactions ?? [],
              `/messages/classic/${peer}`,
            );
          else
            for (const file of message.attachments) {
              downloadNews(
                file.contentId,
                file.state,
                file.plaintextBytes,
                `/messages/classic/${peer}`,
              );
            }
        }
      }
    }
  }

  function readCallSource(now: number) {
    const { names, friends } = contacts();
    const calls = dmCallLogStore.getState();
    if (calls.accountId === accountId)
      for (const [peer, entries] of Object.entries(calls.peers)) {
        if (!diff.changedSource(changed, entries)) continue;
        const result = diff.diffCallHistory(entries, watchedCalls, names.get(peer) ?? "", now);
        returnedCalls[peer] = Math.max(returnedCalls[peer] ?? 0, result.returnedAt);
        for (const event of result.events) {
          watchedCalls.add(event.id.slice(7));
          emit(event, true);
        }
      }
    const call = dmCallStore.getState().state.call;
    if (dmCallStore.getState().accountId === accountId && call?.direction === "outgoing") {
      returnedCalls[call.peerAccountId] = call.startedAtMs;
    }
  }

  function readShareSource(now: number) {
    const { names, friends } = contacts();
    const shares = screenShareStore.getState().state.streams;
    if (allowed("screenShare") && diff.changedSource(changed, shares)) {
      const peers = shares
        .filter(
          (stream) => stream.info.source === "screen" && stream.sharer.accountId !== accountId,
        )
        .map((stream) => ({
          id: `${stream.sharer.accountId}:${stream.info.generation}`,
          peer: stream.sharer.accountId,
        }));
      for (const event of diff.diffPresence(
        sharesSeen,
        peers,
        friends,
        names,
        "screenShare",
        "",
        now,
      )) {
        emit(event);
      }
      sharesSeen = new Set(peers.map((peer) => peer.id));
    }
  }

  function readReleaseSource(now: number) {
    const version = updateStore.getState().release?.version ?? null;
    for (const event of diff.diffRelease(lastUpdate, version, now)) emit(event);
    lastUpdate = version;
  }
  return {
    readChannelMessages,
    read(now: number) {
      readConversationSource();
      readCallSource(now);
      readShareSource(now);
      readReleaseSource(now);
    },
    facts: () => ({ directRead, returnedCalls }),
  };
}
