// The shared-content rows of a DM conversation and of a Space channel (test round 1, T23): what
// each backend page becomes for the panel, and when a conversation's newest messages may have
// changed what the panel shows.

import type {
  DmSharedContentPage,
  ScopedSharedContentPage,
} from "../../../bridge/dmAttachmentsBridge";
import type { DmAttachmentSnapshot, ConversationMessageSnapshot } from "../../../bridge/backend";
import type { ScopedMessage, ScopedMessageAttachment } from "../../../bridge/scopedMessageDto";

import type { SharedPage } from "./sharedContentController";
import type { SharedRow } from "./sharedContentModel";

/** The DM a shared link came from. */
export interface DmSharedLinkOrigin {
  deliveryId: string;
  direction: "incoming" | "outgoing";
}

/** The DM a shared file came from, and the file as the page names it. */
export interface DmSharedFileOrigin extends DmSharedLinkOrigin {
  attachment: DmAttachmentSnapshot;
}

export type DmSharedRow = SharedRow<DmSharedFileOrigin, DmSharedLinkOrigin>;
export type DmSharedFileRow = Extract<DmSharedRow, { kind: "file" }>;

export function dmSharedRows(page: DmSharedContentPage): SharedPage<DmSharedRow> {
  return {
    rows: page.entries.map((entry): DmSharedRow => {
      const origin = { deliveryId: entry.deliveryId, direction: entry.direction };
      if (entry.item.kind === "link") {
        return {
          kind: "link",
          key: `${entry.deliveryId}:${entry.item.url}`,
          createdAtMs: entry.createdAtMs,
          url: entry.item.url,
          origin,
        };
      }
      const attachment = entry.item.attachment;
      return {
        kind: "file",
        key: `${entry.deliveryId}:${attachment.contentId}`,
        createdAtMs: entry.createdAtMs,
        fileName: attachment.fileName,
        mediaType: attachment.mediaType,
        sizeBytes: attachment.plaintextBytes,
        origin: { ...origin, attachment },
      };
    }),
    next: page.nextBeforeSeq,
  };
}

/** The message a shared link of a Space channel came from. */
export interface ScopedSharedLinkOrigin {
  createOperationId: string;
  authorAccountId: string;
}

/** The message a shared file came from, and the file as the channel names it. */
export interface ScopedSharedFileOrigin extends ScopedSharedLinkOrigin {
  attachment: ScopedMessageAttachment;
}

export type ScopedSharedRow = SharedRow<ScopedSharedFileOrigin, ScopedSharedLinkOrigin>;
export type ScopedSharedFileRow = Extract<ScopedSharedRow, { kind: "file" }>;

/**
 * Which rows of a Space channel's panel stay out of it: a blocked author's files and links, as the
 * timeline collapses their messages (decided as on Discord). `blocked` is the reader's blocked
 * accounts, current after a Block or an Unblock (`scopedBlockedAuthors`).
 */
export function scopedRowHidden(blocked: ReadonlySet<string>): (row: ScopedSharedRow) => boolean {
  return (row) => blocked.has(row.origin.authorAccountId);
}

export function scopedSharedRows(page: ScopedSharedContentPage): SharedPage<ScopedSharedRow> {
  return {
    rows: page.entries.map((entry): ScopedSharedRow => {
      const origin = { createOperationId: entry.createOperationId, authorAccountId: entry.authorAccountId };
      if (entry.item.kind === "link") {
        return {
          kind: "link",
          key: `${entry.createOperationId}:${entry.item.url}`,
          createdAtMs: entry.createdAtMs,
          url: entry.item.url,
          origin,
        };
      }
      const attachment = entry.item.attachment;
      return {
        kind: "file",
        key: `${entry.createOperationId}:${attachment.originOperationId}`,
        createdAtMs: entry.createdAtMs,
        fileName: attachment.fileName,
        mediaType: attachment.mediaType,
        sizeBytes: attachment.plaintextBytes,
        origin: { ...origin, attachment },
      };
    }),
    next: page.nextCursor,
  };
}

/** How many of a conversation's newest messages the panel's refresh signal looks at. */
const SIGNAL_MESSAGES = 8;

const HAS_LINK = /https?:\/\//iu;

/**
 * A key that changes when one of a DM conversation's newest messages carries a file or a link, so the
 * open panel reads its newest page again (pure; `messages` newest first). Null while none does.
 */
export function dmSharedSignal(messages: readonly ConversationMessageSnapshot[]): string | null {
  const sharing = messages
    .slice(0, SIGNAL_MESSAGES)
    .filter((message) => message.attachments.length > 0 || HAS_LINK.test(message.text))
    .map((message) => message.deliveryId);
  return sharing.length === 0 ? null : sharing.join(",");
}

/** The same for a Space channel's newest messages (`messages` newest first). */
export function scopedSharedSignal(messages: readonly ScopedMessage[]): string | null {
  const sharing = messages
    .slice(0, SIGNAL_MESSAGES)
    .filter(
      (message) =>
        message.content.kind === "available" &&
        (message.content.attachments.length > 0 || HAS_LINK.test(message.content.text ?? "")),
    )
    .map((message) => message.createOperationId);
  return sharing.length === 0 ? null : sharing.join(",");
}
