// What the line above a reply says of the message it answers (test round 1, T20). The backend
// resolves the quoted message afresh on every read (`ScopedMessageReply`,
// `ConversationReplySnapshot`): it may be there, be deleted, or be missing (not held here, in
// another channel, hidden by the reader's history, or not decryptable yet). Only a message that
// is there can be jumped to. Pure.

import type { ConversationReplySnapshot } from "../../bridge/backend";
import type { ScopedMessageReply } from "../../bridge/scopedMessageDto";
import { plainText } from "../../shared/ui/composite/messageMarkup/markupText";

import { messageMarkup } from "./spaceLinks";

/** What stands for a spoiler in a quoted line: it must not tell what the spoiler hides. */
const SPOILER_MASK = "\u2588\u2588\u2588";

export type ReplyQuoteFacts =
  | {
      state: "available";
      authorAccountId: string | null;
      authorName: string;
      /** One line, without markup; empty for a message with no text (an attachment alone). */
      excerpt: string;
      hasAttachments: boolean;
      /** The quoted expression to localize instead of the excerpt. */
      expression: "gif" | "sticker" | null;
    }
  | { state: "deleted" }
  | { state: "missing" };

/**
 * The backend's excerpt (the first line of the message, at most 120 characters) as the quote
 * shows it: the message's marks read away ("**hi**" is "hi"), a spoiler masked, and white space
 * folded to single spaces.
 */
export function quoteExcerpt(excerpt: string | null): string {
  if (excerpt === null) return "";
  return plainText(messageMarkup.parse(excerpt), SPOILER_MASK).replace(/\s+/gu, " ").trim();
}

/** The quote of a Space reply; `nameOf` names an account as the channel names its authors. */
export function spaceReplyFacts(
  reply: ScopedMessageReply,
  nameOf: (accountId: string) => string,
): ReplyQuoteFacts {
  if (reply.state !== "available") return { state: reply.state };
  const authorName =
    reply.authorAccountId === null
      ? (reply.authorDisplayName ?? "")
      : nameOf(reply.authorAccountId);
  return {
    state: "available",
    authorAccountId: reply.authorAccountId,
    authorName,
    excerpt: quoteExcerpt(reply.excerpt),
    hasAttachments: reply.hasAttachments,
    expression: reply.expression ?? null,
  };
}

/** The people of a conversation, by name. */
export interface ConversationNames {
  /** The reader's account. */
  accountId: string;
  selfName: string;
  peerName: string;
}

/** The quote of a direct-message reply. */
export function dmReplyFacts(
  reply: ConversationReplySnapshot,
  names: ConversationNames,
): ReplyQuoteFacts {
  if (reply.state !== "available") return { state: "missing" };
  return {
    state: "available",
    authorAccountId: reply.authorAccountId,
    authorName: reply.authorAccountId === names.accountId ? names.selfName : names.peerName,
    excerpt: quoteExcerpt(reply.excerpt),
    hasAttachments: false,
    expression: reply.expression ?? null,
  };
}
