// Replies from the composer's side (test round 1, T20): the message a reader chose to answer, as the
// composer's "Replying to" strip shows it and as a send carries it. Pure.

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";

/** The most characters of an excerpt (`REPLY_EXCERPT_CHARS` in `hub-app`, `SCOPED_REPLY_EXCERPT_CHARS`). */
export const REPLY_EXCERPT_CHARS = 120;

/** The message a reader is answering: what the strip shows, and what the send passes as `replyTo`. */
export interface ComposerReply {
  /** A channel message's `createOperationId`, or a DM's `deliveryId`: what `replyTo` takes. */
  targetId: string;
  authorAccountId: string;
  /** The name the reader knows the author by (empty for the reader's own message). */
  authorName: string;
  /** The reader wrote the message being answered. */
  own: boolean;
  /** Its first line, at most `REPLY_EXCERPT_CHARS` characters; empty for a message with only files. */
  excerpt: string;
  hasAttachments: boolean;
}

/** Whether a key press on a focused message row answers it: a bare R. */
export function isReplyKey(event: {
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}): boolean {
  return event.key.toLowerCase() === "r" && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
}

/** The first non-blank line of `text`, cut to `REPLY_EXCERPT_CHARS` characters (code points, never half a pair). */
export function replyExcerpt(text: string | null): string {
  if (text === null) return "";
  const line = text.split(/\r\n|\r|\n/u).find((candidate) => candidate.trim().length > 0);
  if (line === undefined) return "";
  const trimmed = line.trim();
  const characters = [...trimmed];
  return characters.length <= REPLY_EXCERPT_CHARS ? trimmed : characters.slice(0, REPLY_EXCERPT_CHARS).join("");
}

/**
 * The reply to a channel message, or null where it cannot be answered: a message that is deleted,
 * cannot be read yet, or is still a pending row (no operation id of the backend's exists for it).
 */
export function scopedReplyOf(
  message: ScopedMessage,
  localAccountId: string,
  authorName: string,
): ComposerReply | null {
  if (message.content.kind !== "available") return null;
  const own = message.authorAccountId === localAccountId;
  return {
    targetId: message.createOperationId,
    authorAccountId: message.authorAccountId,
    authorName: own ? "" : authorName,
    own,
    excerpt: replyExcerpt(message.content.text),
    hasAttachments: message.content.attachments.length > 0,
  };
}

/** The reply to a direct message; `peerName` names its author unless the reader wrote it. */
export function directReplyOf(
  message: ConversationMessageSnapshot,
  localAccountId: string,
  peerName: string,
): ComposerReply {
  const own = message.direction === "outgoing";
  return {
    targetId: message.deliveryId,
    authorAccountId: own ? localAccountId : message.peerAccountId,
    authorName: own ? "" : peerName,
    own,
    excerpt: replyExcerpt(message.text),
    hasAttachments: message.attachments.length > 0,
  };
}
