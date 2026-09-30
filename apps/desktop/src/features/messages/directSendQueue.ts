// The direct messages' send queue (MC3 finding F2, `state/sendQueue.ts`): one
// queue per conversation (`${accountId}:${peerAccountId}`), sending each
// conversation's messages in order through `send_packet`, then refreshing
// that conversation's newest page (coalesced, `refreshNewest`). The delivery id is what the page shows
// once the message lands, and what a pending row settles on. The open
// conversation hears each confirmed send (`onDirectSent`) for its delivery
// ticks and the snapshot the response carries.
//
// A message with files (test round 1, T29h) waits in the same queue, in its place among the text
// messages: its target carries the picked files (`DmSendFiles`), its text is the caption, and it
// goes out through `dm_send_attachments`, which consumes the backend's selection. A failed one
// keeps the selection for a retry, and its pending row lists the files meanwhile.
//
// A message that answers another (test round 1, T20) carries it in its target: the send passes its
// delivery id as `replyTo` (`send_direct_message`, or `dm_send_attachments` with files), and the
// pending row quotes it until the conversation holds the message.

import { useStore } from "zustand";

import { uiSound } from "../../app/sounds/uiSounds";
import {
  commandErrorCode,
  sendDirectMessage,
  sendPacket,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import {
  createSendQueue,
  nextLocalSendId,
  type PendingSend,
  type SendQueue,
  type SendQueueDependencies,
  type SendStatus,
} from "../../state/sendQueue";

import type { ComposerReply } from "../composer/replyModel";

import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { pendingDmAttachments, type DmSendFiles } from "./dmAttachmentModel";
import { encodeMessageDraft, MESSAGE_TEXT_CONTENT_TYPE } from "./messagesModel";

export interface DirectSendTarget {
  accountId: string;
  peerAccountId: string;
  /** The files this message carries; its text is then their caption. */
  files?: DmSendFiles;
  /** The message this one answers. */
  replyTo?: ComposerReply;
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

/**
 * Sends one queued message: a caption with its files through `dm_send_attachments` (an empty
 * caption is none), else the text as `send_packet` takes it, or as `send_direct_message` when it
 * answers another; a draft that does not encode is refused. An answer passes the delivery id of
 * the DM it answers.
 */
export async function sendDirect(target: DirectSendTarget, text: string): Promise<PacketDeliveryResponse> {
  const replyTo = target.replyTo?.targetId ?? null;
  if (target.files !== undefined) {
    return dmSendAttachments(
      target.peerAccountId,
      text.trim().length > 0 ? text : null,
      target.files.selection,
      replyTo,
    );
  }
  const payload = encodeMessageDraft(text);
  if (payload.kind === "invalid") throw { code: `message_${payload.reason}` };
  if (replyTo !== null) return sendDirectMessage(target.peerAccountId, text, replyTo);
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
      if (target.files !== undefined) uiSound("transferDone");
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
    sendDirect,
    (target) => void conversationQueryAdapter.refreshAfterSend(target.accountId, target.peerAccountId),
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

/**
 * A pending row as the timeline draws a message (pure): outgoing, under its local id, with its
 * files, and quoting the DM it answers as the confirmed message will.
 */
export function pendingDirectMessage(row: DirectPendingSend): ConversationMessageSnapshot {
  const reply = row.target.replyTo;
  return {
    direction: "outgoing",
    peerAccountId: row.target.peerAccountId,
    deliveryId: row.localId,
    packetId: "",
    createdAtMs: row.createdAtMs,
    admittedAtMs: row.createdAtMs,
    archiveSeq: "",
    text: row.text,
    replyTo:
      reply === undefined
        ? null
        : {
            deliveryId: reply.targetId,
            state: "available",
            authorAccountId: reply.authorAccountId,
            excerpt: reply.excerpt,
            mentionsReader: false,
          },
    attachments: pendingDmAttachments(row.localId, row.target.files?.files ?? []),
  };
}
