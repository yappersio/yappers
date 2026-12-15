// The Space channels' send queue (MC3 finding F2, `state/sendQueue.ts`): one
// queue per channel (`${spaceId}:${channelId}`), sending each channel's
// messages in order through `scopedSendMessage`, then refreshing that
// channel's page (coalesced). The message's own id (`messageId`) is what the
// page shows once it lands, and what a pending row settles on. A message that
// answers another (test round 1, T20) carries it in its target: the send
// passes it as `replyTo`, and the pending row quotes it until the page holds
// the message.
//
// FE-02: every message is kept on this device before it is queued
// (`scopedSendDurability`, `state/sendQueue.ts`) and goes out naming its send
// request, whose commit drops the kept row; a refused keep gives the composer
// its draft back.

import { useStore } from "zustand";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedSendMessage, type ScopedMessageSentResponse } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import {
  discardPendingSend,
  markPendingSend,
  newSendRequestId,
  putPendingSend,
} from "../../bridge/pendingSendsBridge";
import { encodeSendIntent } from "../../state/sendIntents";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  createSendQueue,
  nextLocalSendId,
  type PendingSend,
  type SendQueue,
  type SendQueueDependencies,
  type SendQueueDurability,
  type SendQueueState,
  type SendStatus,
} from "../../state/sendQueue";

import type { ComposerReply } from "../composer/replyModel";
import type { SpaceReference } from "../../state/sendIntents";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { threadScopeId } from "./threads/threadModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { redactReferences, withPrivateChannelSpans, type ChannelSource } from "./sendRedaction";

export interface ScopedSendTarget {
  spaceId: string;
  channelId: string;
  /** The thread (its anchor) the message is written into: it has a queue and pending rows of its own. */
  thread?: string;
  /** The message this one answers (test round 1, T20): its pending row quotes it until confirmed. */
  replyTo?: ComposerReply;
  /** The people the mention picker picked (P-PRESENCE-SCALE D4). */
  mentions?: readonly string[];
  /** #220: the references the composer recorded, spans in UTF-16 units of the text. */
  references?: readonly SpaceReference[];
}

export type ScopedPendingSend = PendingSend<ScopedSendTarget>;

export function scopedSendKey(spaceId: string, channelId: string): string {
  return `${spaceId}:${channelId}`;
}

/** The queue a target belongs to: its channel's, or its thread's own. */
export function scopedTargetKey(target: ScopedSendTarget): string {
  return scopedSendKey(
    target.spaceId,
    target.thread === undefined ? target.channelId : threadScopeId(target.channelId, target.thread),
  );
}

/**
 * FE-02: every channel message is kept natively until it commits, with its references completed by
 * the send boundary's rule against the channels known now (send queue invariants 4 and 5).
 */
export const scopedSendDurability: SendQueueDurability<ScopedSendTarget> = {
  keeps: () => true,
  newRequestId: newSendRequestId,
  put: (requestId, target, text) =>
    putPendingSend(
      requestId,
      encodeSendIntent({
        kind: "space",
        spaceId: target.spaceId,
        channelId: target.channelId,
        ...(target.thread === undefined ? {} : { thread: target.thread }),
        text,
        ...(target.replyTo === undefined ? {} : { replyTo: target.replyTo }),
        ...(target.mentions === undefined || target.mentions.length === 0
          ? {}
          : { mentions: target.mentions }),
        references: withPrivateChannelSpans(text, target.references ?? [], scopedChannelSource.known(target.spaceId) ?? []),
      }),
    ),
  mark: markPendingSend,
  discard: discardPendingSend,
};

/** The channel queue's wiring over the bridge and the query store (tests pass their own `send` and durability). */
export function scopedSendDependencies(
  send: (target: ScopedSendTarget, text: string, requestId: string | null) => Promise<ScopedMessageSentResponse>,
  refresh: (target: ScopedSendTarget) => void,
  durability?: SendQueueDurability<ScopedSendTarget>,
): SendQueueDependencies<ScopedSendTarget, ScopedMessageSentResponse> {
  return {
    keyOf: scopedTargetKey,
    send,
    confirmationIdOf: (result) => result.messageId,
    onSent: (target) => refresh(target),
    errorCodeOf: commandErrorCode,
    // The Space is still applying a permission change: the send succeeds shortly.
    transient: (errorCode) => errorCode === "scoped_busy",
    now: () => Date.now(),
    newLocalId: nextLocalSendId,
    ...(TRACE_LATENCY ? { trace: traceLatency } : {}),
    ...(durability === undefined ? {} : { durability }),
  };
}

/** The Space's channels as its channel list last read them; null while that list was never read. */
export const scopedChannelSource: ChannelSource = {
  known(spaceId) {
    const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
    if (entry?.kind !== "channels") return null;
    return entry.status === "ready" || entry.status === "refreshing" || entry.channels.length > 0 ? entry.channels : null;
  },
  load: (spaceId) => fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId),
};

/**
 * Sends one queued message, as an answer when its target carries the message it answers, naming
 * its kept send request when it has one (FE-02). The one boundary every channel text send passes:
 * a private channel's "#name" no picked span covers gets one here (`sendRedaction.ts`).
 */
export async function sendScoped(
  target: ScopedSendTarget,
  text: string,
  requestId: string | null = null,
): Promise<ScopedMessageSentResponse> {
  const references = await redactReferences(target.spaceId, text, target.references ?? [], scopedChannelSource);
  const args = [
    target.spaceId,
    target.channelId,
    text,
    target.replyTo?.targetId ?? null,
    target.mentions ?? [],
    references,
    requestId,
  ] as const;
  return target.thread === undefined ? scopedSendMessage(...args) : scopedSendMessage(...args, target.thread);
}

/** Held until the launch reload of the kept messages ends (`features/composer/durableSends.ts`). */
export const scopedSendQueue: SendQueue<ScopedSendTarget> = createSendQueue({
  ...scopedSendDependencies(
    sendScoped,
    // A thread's page is read again on the backend's change notice, as the thread panel does.
    (target) => {
      if (target.thread === undefined) void loadScopedChannelMessages(scopedSpaceQueryStore, target.spaceId, target.channelId);
    },
    scopedSendDurability,
  ),
  heldAtStart: true,
});

const NO_ROWS: readonly ScopedPendingSend[] = [];

/**
 * A pending row as the timeline draws a message (pure): the reader's own,
 * with its text, under its local id, at the time it was written; an answer
 * quotes the message it answers as the confirmed one will.
 */
export function pendingScopedMessage(row: ScopedPendingSend, localAccountId: string): ScopedMessage {
  const reply = row.target.replyTo;
  return {
    messageId: row.localId,
    createOperationId: row.localId,
    authorAccountId: localAccountId,
    authorDeviceId: "",
    createdAtMs: row.createdAtMs,
    edited: false,
    content: { kind: "available", text: row.text, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo:
      reply === undefined
        ? null
        : {
            targetOperationId: reply.targetId,
            state: "available",
            authorAccountId: reply.authorAccountId,
            authorDisplayName: reply.own ? null : reply.authorName,
            excerpt: reply.excerpt,
            hasAttachments: reply.hasAttachments,
            mentionsReader: false,
          },
  };
}

/** One channel's pending rows, in the order written (changes only when a row comes or goes). */
export function useScopedPendingRows(spaceId: string, channelId: string): readonly ScopedPendingSend[] {
  return useStore(scopedSendQueue.store, (state) => state.rows[scopedSendKey(spaceId, channelId)] ?? NO_ROWS);
}

/** Every row's status (one object, replaced on each change). */
export function useScopedSendStatus(): SendQueueState<ScopedSendTarget>["status"] {
  return useStore(scopedSendQueue.store, (state) => state.status);
}

/** One row's status (none for a confirmed message, `localId` null); a row reads only its own. */
export function useScopedPendingStatus(localId: string | null): SendStatus | undefined {
  return useStore(scopedSendQueue.store, (state) => (localId === null ? undefined : state.status[localId]));
}

/** Confirmed message ids to the local ids their rows were shown under. */
export function useScopedSendAliases(): ReadonlyMap<string, string> {
  return useStore(scopedSendQueue.store, (state) => state.aliases);
}
