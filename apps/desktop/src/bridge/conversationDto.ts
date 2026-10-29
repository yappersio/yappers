import type { ConversationPageResponse, ConversationAroundResponse, ConversationMessageSnapshot,
  ConversationReplySnapshot } from "./backend";
import { parseDmAttachment } from "./dmAttachmentDto";
import { assertNativeCounter } from "./sessionBinding";
import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertClosedValue, assertNonEmptyString, assertOptionalString,
  assertSafeCount, assertScopedId, assertShortId, record } from "./scopedValidation";

export function parseConversationPage(value: unknown): ConversationPageResponse {
  const page = record(value, "Conversation page");
  assertSafeCount(page.revision, "Conversation revision");
  assertOptionalString(page.nextBeforeSeq, "Conversation cursor");
  if (page.readThroughSeq !== null) assertNativeCounter(page.readThroughSeq, "Read through sequence");
  if (page.readThroughCreatedAtMs !== null) assertSafeCount(page.readThroughCreatedAtMs, "Read through time");
  const messages = array(page.messages, "Conversation messages").map(parseMessage);
  return { revision: page.revision, messages, nextBeforeSeq: page.nextBeforeSeq,
    readThroughSeq: page.readThroughSeq, readThroughCreatedAtMs: page.readThroughCreatedAtMs };
}

export function parseConversationAround(value: unknown): ConversationAroundResponse {
  const row = record(value, "Conversation around page");
  assertBoolean(row.hasNewer, "Conversation newer flag");
  return { ...parseConversationPage(row), hasNewer: row.hasNewer };
}

function parseMessage(value: unknown): ConversationMessageSnapshot {
  const message = record(value, "Conversation message");
  assertClosedValue(message.direction, ["incoming", "outgoing"], "Message direction");
  assertScopedId(message.peerAccountId, "Message peer");
  assertShortId(message.deliveryId, "Message delivery");
  assertScopedId(message.packetId, "Message packet");
  assertSafeCount(message.createdAtMs, "Message creation time");
  assertSafeCount(message.admittedAtMs, "Message admission time");
  assertNativeCounter(message.archiveSeq, "Message archive sequence");
  if (typeof message.text !== "string") throw new BridgeValidationError("Message text is invalid");
  if (message.pageCursor !== undefined) assertNonEmptyString(message.pageCursor, "Message page cursor");
  if (message.editedAtMs !== undefined && message.editedAtMs !== null)
    assertSafeCount(message.editedAtMs, "Message edit time");
  if (message.unreadable !== undefined) assertBoolean(message.unreadable, "Unreadable message");
  const replyTo = message.replyTo === null ? null : parseReply(message.replyTo);
  const attachments = array(message.attachments, "Message attachments").map(parseDmAttachment);
  if (message.reactions !== undefined) {
    for (const value of array(message.reactions, "Message reactions")) {
      const reaction = record(value, "Message reaction");
      assertNonEmptyString(reaction.emoji, "Reaction emoji");
      assertSafeCount(reaction.count, "Reaction count");
      assertBoolean(reaction.reactedByMe, "Local reaction");
    }
  }
  return { ...message, replyTo, attachments } as unknown as ConversationMessageSnapshot;
}

function parseReply(value: unknown): ConversationReplySnapshot {
  const reply = record(value, "Message reply");
  assertShortId(reply.deliveryId, "Reply delivery");
  assertClosedValue(reply.state, ["available", "missing"], "Reply state");
  assertBoolean(reply.mentionsReader, "Reply mention");
  assertOptionalString(reply.excerpt, "Reply excerpt");
  if (reply.authorAccountId !== null) assertScopedId(reply.authorAccountId, "Reply author");
  if (reply.state === "available" ? reply.authorAccountId === null || reply.excerpt === null
    : reply.authorAccountId !== null || reply.excerpt !== null) {
    throw new BridgeValidationError("Reply availability is invalid");
  }
  return reply as unknown as ConversationReplySnapshot;
}
