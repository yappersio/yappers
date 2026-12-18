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
//
// FE-02: a text message is kept on this device before the composer clears (`directSendDurability`,
// `state/sendQueue.ts`), and goes out through `send_direct_message` naming its send request, whose
// enqueue drops the kept row. A message with files is not kept: its picked files are this
// session's own.

import { useStore } from "zustand";

import { uiSound } from "../../app/sounds/uiSounds";
import {
  commandErrorCode,
  sendDirectMessage,
  type ConversationMessageSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import { dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { outgoingVideoPosters } from "../attachments/outgoingVideoPosters";
import {
  discardPendingSend,
  markPendingSend,
  newSendRequestId,
  putPendingSend,
} from "../../bridge/pendingSendsBridge";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import { encodeSendIntent } from "../../state/sendIntents";
import {
  createSendQueue,
  nextLocalSendId,
  type PendingSend,
  type SendQueue,
  type SendQueueDependencies,
  type SendQueueDurability,
  type SendStatus,
} from "../../state/sendQueue";

import type { ComposerReply } from "../composer/replyModel";

import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { dmTray, dmTrayKey } from "./dmTrayStore";
import { pendingDmAttachments, type DmSendFiles } from "./dmAttachmentModel";
import { encodeMessageDraft } from "./messagesModel";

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
 * caption is none), else the text through `send_direct_message`, kept under its send request
 * when it has one (FE-02); a draft that does not encode is
 * refused. An answer passes the delivery id of the DM it answers.
 */
export async function sendDirect(
  target: DirectSendTarget,
  text: string,
  requestId: string | null = null,
): Promise<PacketDeliveryResponse> {
  const replyTo = target.replyTo?.targetId ?? null;
  if (target.files !== undefined) {
    const files = target.files;
    const trayKey = dmTrayKey({ accountId: target.accountId, peerAccountId: target.peerAccountId });
    // Session-only files stay valid only while the conversation's tray holds that selection.
    const live = () => {
      const held = dmTray.store.getState().trays[trayKey]?.selection;
      return held?.selectionToken === files.selection.selectionToken
        && held.generation === files.selection.generation;
    };
    const videoPosters = await outgoingVideoPosters(
      { kind: "directMessage", peerAccountId: target.peerAccountId },
      target.files.selection,
      target.files.files,
      undefined,
      live,
    );
    return dmSendAttachments(
      target.peerAccountId,
      text.trim().length > 0 ? text : null,
      target.files.selection,
      replyTo,
      false,
      videoPosters,
    );
  }
  const payload = encodeMessageDraft(text);
  if (payload.kind === "invalid") throw { code: `message_${payload.reason}` };
  return sendDirectMessage(target.peerAccountId, text, replyTo, requestId);
}

/** FE-02: a text DM is kept natively until it commits; one with files is this session's alone. */
export const directSendDurability: SendQueueDurability<DirectSendTarget> = {
  keeps: (target) => target.files === undefined,
  newRequestId: newSendRequestId,
  put: (requestId, target, text) =>
    putPendingSend(
      requestId,
      encodeSendIntent({
        kind: "direct",
        peerAccountId: target.peerAccountId,
        text,
        ...(target.replyTo === undefined ? {} : { replyTo: target.replyTo }),
      }),
    ),
  mark: markPendingSend,
  discard: discardPendingSend,
};

/** The conversation queue's wiring (tests pass their own `send`, `refresh` and durability). */
export function directSendDependencies(
  send: (target: DirectSendTarget, text: string, requestId: string | null) => Promise<PacketDeliveryResponse>,
  refresh: (target: DirectSendTarget) => void,
  durability?: SendQueueDurability<DirectSendTarget>,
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
    ...(durability === undefined ? {} : { durability }),
  };
}

/** Held until the launch reload of the kept messages ends (`features/composer/durableSends.ts`). */
export const directSendQueue: SendQueue<DirectSendTarget> = createSendQueue({
  ...directSendDependencies(
    sendDirect,
    // A mounted timeline owns the writer's decision to leave a detached window.
    (target) => void conversationQueryAdapter.refreshAfterSend(target.accountId, target.peerAccountId, false),
    directSendDurability,
  ),
  heldAtStart: true,
});

/** Files have no restartable selection token: callers keep their tray until native acceptance. */
export function sendDirectFiles(target: DirectSendTarget, text: string): Promise<void> {
  const id = directSendQueue.enqueue(target, text);
  return new Promise((resolve, reject) => {
    const stop = directSendQueue.store.subscribe(state => {
      const status = state.status[id];
      if (status === undefined) { stop(); reject({ code: "send_cancelled" }); }
      else if (status.state === "sent") { stop(); resolve(); }
      else if (status?.state === "failed") {
        stop(); directSendQueue.discard(id); reject({ code: status.errorCode });
      }
    });
  });
}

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
