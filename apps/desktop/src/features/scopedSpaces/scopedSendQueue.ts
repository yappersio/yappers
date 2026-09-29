// The Space channels' send queue (MC3 finding F2, `state/sendQueue.ts`): one
// queue per channel (`${spaceId}:${channelId}`), sending each channel's
// messages in order through `scopedSendMessage`, then refreshing that
// channel's page (coalesced). The message's own id (`messageId`) is what the
// page shows once it lands, and what a pending row settles on.

import { useStore } from "zustand";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedSendMessage, type ScopedMessageSentResponse } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  createSendQueue,
  nextLocalSendId,
  type PendingSend,
  type SendQueue,
  type SendQueueDependencies,
  type SendQueueState,
  type SendStatus,
} from "../../state/sendQueue";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ScopedSendTarget {
  spaceId: string;
  channelId: string;
}

export type ScopedPendingSend = PendingSend<ScopedSendTarget>;

export function scopedSendKey(spaceId: string, channelId: string): string {
  return `${spaceId}:${channelId}`;
}

/** The channel queue's wiring over the bridge and the query store (tests pass their own `send`). */
export function scopedSendDependencies(
  send: (target: ScopedSendTarget, text: string) => Promise<ScopedMessageSentResponse>,
  refresh: (target: ScopedSendTarget) => void,
): SendQueueDependencies<ScopedSendTarget, ScopedMessageSentResponse> {
  return {
    keyOf: (target) => scopedSendKey(target.spaceId, target.channelId),
    send,
    confirmationIdOf: (result) => result.messageId,
    onSent: (target) => refresh(target),
    errorCodeOf: commandErrorCode,
    now: () => Date.now(),
    newLocalId: nextLocalSendId,
    ...(TRACE_LATENCY ? { trace: traceLatency } : {}),
  };
}

export const scopedSendQueue: SendQueue<ScopedSendTarget> = createSendQueue(
  scopedSendDependencies(
    (target, text) => scopedSendMessage(target.spaceId, target.channelId, text),
    (target) => void loadScopedChannelMessages(scopedSpaceQueryStore, target.spaceId, target.channelId),
  ),
);

const NO_ROWS: readonly ScopedPendingSend[] = [];

/**
 * A pending row as the timeline draws a message (pure): the reader's own,
 * with its text, under its local id, at the time it was written.
 */
export function pendingScopedMessage(row: ScopedPendingSend, localAccountId: string): ScopedMessage {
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
    replyTo: null,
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
