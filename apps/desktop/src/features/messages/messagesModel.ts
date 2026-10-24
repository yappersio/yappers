import type {
  ContactSnapshot,
  ConversationMessageSnapshot,
} from "../../bridge/backend";
import { DM_ATTACHMENTS_TEXT_BYTES } from "../../bridge/dmAttachmentsBridge";
import { characterLength, MESSAGE_COUNTER_FROM, MESSAGE_TEXT_MAX_CHARACTERS } from "../../shared/format/textLimits";
import type { ComposerCounter } from "../../shared/ui/composite/sendMorphModel";

export type ConversationEligibility =
  | { kind: "selection"; accepted: ContactSnapshot[] }
  | { kind: "eligible"; contact: ContactSnapshot }
  | { kind: "ineligible"; reason: "missing" | "relationship" };

export function conversationEligibility(
  contacts: readonly ContactSnapshot[],
  peerAccountId: string | undefined,
): ConversationEligibility {
  const accepted = contacts.filter((contact) => contact.state === "accepted");
  if (peerAccountId === undefined) {
    return { kind: "selection", accepted };
  }
  const contact = contacts.find(
    (candidate) => candidate.accountId === peerAccountId,
  );
  if (contact === undefined) {
    return { kind: "ineligible", reason: "missing" };
  }
  if (contact.state !== "accepted") {
    return { kind: "ineligible", reason: "relationship" };
  }
  return { kind: "eligible", contact };
}

export function mergeNewestFirstMessages(
  current: readonly ConversationMessageSnapshot[],
  incoming: readonly ConversationMessageSnapshot[],
  placement: "replace" | "newer" | "older",
): ConversationMessageSnapshot[] {
  const source =
    placement === "replace"
      ? incoming
      : placement === "newer"
        ? [...incoming, ...current]
        : [...current, ...incoming];
  const deliveryIds = new Set<string>();
  const archiveSequences = new Set<string>();
  return source.filter((message) => {
    if (
      deliveryIds.has(message.deliveryId) ||
      archiveSequences.has(message.archiveSeq)
    ) {
      return false;
    }
    deliveryIds.add(message.deliveryId);
    archiveSequences.add(message.archiveSeq);
    return true;
  });
}

export function chronologicalMessages(
  newestFirst: readonly ConversationMessageSnapshot[],
): ConversationMessageSnapshot[] {
  return [...newestFirst].reverse();
}

export function compareDecimalStrings(left: string, right: string): number {
  if (left.length !== right.length) {
    return left.length < right.length ? -1 : 1;
  }
  return left === right ? 0 : left < right ? -1 : 1;
}

export function highestIncomingArchiveSequence(
  messages: readonly ConversationMessageSnapshot[],
): string | null {
  let highest: string | null = null;
  for (const message of messages) {
    if (
      message.direction === "incoming" &&
      (highest === null ||
        compareDecimalStrings(message.archiveSeq, highest) > 0)
    ) {
      highest = message.archiveSeq;
    }
  }
  return highest;
}

export const MESSAGE_TEXT_CONTENT_TYPE = "text/plain; charset=utf-8";
/** The DM text's wire byte bound, which every text of `MESSAGE_TEXT_MAX_CHARACTERS` fits. */
export const MESSAGE_TEXT_MAX_BYTES = 16 * 1024;

/**
 * The DM composer's limit and counter: a text DM and a caption alike have at most
 * `MESSAGE_TEXT_MAX_CHARACTERS` characters, counted from `MESSAGE_COUNTER_FROM`, as in Spaces; a
 * caption is also bounded at `DM_ATTACHMENTS_TEXT_BYTES` UTF-8 bytes, as `dm_send_attachments`
 * checks it, so a caption the send would refuse never leaves the composer with its files.
 */
export function dmComposerLimit(withFiles: boolean): { maxLength: number; counter: ComposerCounter } {
  return {
    maxLength: MESSAGE_TEXT_MAX_CHARACTERS,
    counter: withFiles
      ? { showFrom: MESSAGE_COUNTER_FROM, maxBytes: DM_ATTACHMENTS_TEXT_BYTES }
      : { showFrom: MESSAGE_COUNTER_FROM },
  };
}

export type MessageDraftEncoding =
  | { kind: "valid"; payload: Uint8Array; byteLength: number }
  | { kind: "invalid"; reason: "empty" | "too_large"; byteLength: number };

export function encodeMessageDraft(draft: string): MessageDraftEncoding {
  const payload = new TextEncoder().encode(draft);
  if (payload.byteLength === 0) {
    return { kind: "invalid", reason: "empty", byteLength: 0 };
  }
  if (payload.byteLength > MESSAGE_TEXT_MAX_BYTES || characterLength(draft) > MESSAGE_TEXT_MAX_CHARACTERS) {
    return {
      kind: "invalid",
      reason: "too_large",
      byteLength: payload.byteLength,
    };
  }
  return { kind: "valid", payload, byteLength: payload.byteLength };
}
