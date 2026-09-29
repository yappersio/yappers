// The direct messages' send queue (MC3 finding F2, `state/sendQueue.ts`): one
// queue per conversation (`${accountId}:${peerAccountId}`), sending each
// conversation's messages in order through `send_packet`, then refreshing
// that conversation's newest page (coalesced, `refreshNewest`). The delivery id is what the page shows
// once the message lands, and what a pending row settles on. The open
// conversation hears each confirmed send (`onDirectSent`) for its delivery
// ticks and the snapshot the response carries.

import { useStore } from "zustand";

import {
  commandErrorCode,
  sendPacket,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  createSendQueue,
  nextLocalSendId,
  type PendingSend,
  type SendQueue,
  type SendQueueDependencies,
  type SendStatus,
} from "../../state/sendQueue";

import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { encodeMessageDraft, MESSAGE_TEXT_CONTENT_TYPE } from "./messagesModel";

export interface DirectSendTarget {
  accountId: string;
  peerAccountId: string;
}

export type DirectPendingSend = PendingSend<DirectSendTarget>;

export function directSendKey(accountId: string, peerAccountId: string): string {
  return `${accountId}:${peerAccountId}`;
}

type SentListener = (target: DirectSendTarget, response: PacketDeliveryResponse) => void;
const sentListeners = new Set<SentListener>();

/** Hears every confirmed direct send; returns the unsubscribe. */
export function onDirectSent(listener: SentListener): () => void {
  sentListeners.add(listener);
  return () => sentListeners.delete(listener);
}

/** Encodes a message as `send_packet` takes it; a draft that does not encode is refused. */
async function sendDirectText(target: DirectSendTarget, text: string): Promise<PacketDeliveryResponse> {
  const payload = encodeMessageDraft(text);
  if (payload.kind === "invalid") throw { code: `message_${payload.reason}` };
  return sendPacket(target.peerAccountId, MESSAGE_TEXT_CONTENT_TYPE, payload.payload);
}

/** The conversation queue's wiring (tests pass their own `send` and `refresh`). */
export function directSendDependencies(
  send: (target: DirectSendTarget, text: string) => Promise<PacketDeliveryResponse>,
  refresh: (target: DirectSendTarget) => void,
): SendQueueDependencies<DirectSendTarget, PacketDeliveryResponse> {
  return {
    keyOf: (target) => directSendKey(target.accountId, target.peerAccountId),
    send,
    confirmationIdOf: (response) => response.deliveryId,
    onSent: (target, response) => {
      for (const listener of [...sentListeners]) listener(target, response);
      refresh(target);
    },
    errorCodeOf: commandErrorCode,
    now: () => Date.now(),
    newLocalId: nextLocalSendId,
    ...(TRACE_LATENCY ? { trace: traceLatency } : {}),
  };
}

export const directSendQueue: SendQueue<DirectSendTarget> = createSendQueue(
  directSendDependencies(
    sendDirectText,
    (target) => void conversationQueryAdapter.refreshNewest(target.accountId, target.peerAccountId),
  ),
);

const NO_ROWS: readonly DirectPendingSend[] = [];

/** One conversation's pending rows, in the order written. */
export function useDirectPendingRows(accountId: string, peerAccountId: string): readonly DirectPendingSend[] {
  const key = directSendKey(accountId, peerAccountId);
  return useStore(directSendQueue.store, (state) => state.rows[key] ?? NO_ROWS);
}

export function useDirectSendStatus(): Readonly<Record<string, SendStatus>> {
  return useStore(directSendQueue.store, (state) => state.status);
}

/** One row's status (none for a confirmed message, `localId` null). */
export function useDirectPendingStatus(localId: string | null): SendStatus | undefined {
  return useStore(directSendQueue.store, (state) => (localId === null ? undefined : state.status[localId]));
}

export function useDirectSendAliases(): ReadonlyMap<string, string> {
  return useStore(directSendQueue.store, (state) => state.aliases);
}

/** A pending row as the timeline draws a message (pure): outgoing, under its local id. */
export function pendingDirectMessage(row: DirectPendingSend): ConversationMessageSnapshot {
  return {
    direction: "outgoing",
    peerAccountId: row.target.peerAccountId,
    deliveryId: row.localId,
    packetId: "",
    createdAtMs: row.createdAtMs,
    admittedAtMs: row.createdAtMs,
    archiveSeq: "",
    text: row.text,
    replyTo: null,
    attachments: [],
  };
}
