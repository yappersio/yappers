import type { ConversationPageResponse, ConversationAroundResponse, ConversationMessageSnapshot,
  ConversationReplySnapshot, DirectPinnedMessagesResponse } from "./backend";
import { parseDmAttachment } from "./dmAttachmentDto";
import { parseScopedPoll } from "./scopedMessageDto";
import { assertNativeCounter } from "./sessionBinding";
import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertClosedValue, assertNonEmptyString, assertOptionalString,
  assertSafeCount, assertScopedId, assertShortId, exactKeys, record } from "./scopedValidation";

const PAGE_KEYS = ["revision", "locked", "messages", "nextBeforeSeq", "readThroughSeq",
  "readThroughCreatedAtMs"];
const MESSAGE_KEYS = ["direction", "peerAccountId", "deliveryId", "packetId", "createdAtMs",
  "admittedAtMs", "archiveSeq", "pageCursor", "text", "editedAtMs", "unreadable", "replyTo",
  "attachments", "reactions"];
/** Keys the host sends only when they apply (#142 pins, mention marker, #182 friend copy). */
const OPTIONAL_MESSAGE_KEYS = ["mentionsMe", "pinned", "pinnedAtMs", "pinnedByMe", "friendCopy", "poll"];

export function parseConversationPage(value: unknown): ConversationPageResponse {
  const page = record(value, "Conversation page");
  exactKeys(page, PAGE_KEYS, "Conversation page");
  return pageFields(page);
}

export function parseConversationAround(value: unknown): ConversationAroundResponse {
  const row = record(value, "Conversation around page");
  exactKeys(row, [...PAGE_KEYS, "hasNewer"], "Conversation around page");
  assertBoolean(row.hasNewer, "Conversation newer flag");
  return { ...pageFields(row), hasNewer: row.hasNewer };
}

function pageFields(page: Record<string, unknown>): ConversationPageResponse {
  assertSafeCount(page.revision, "Conversation revision");
  assertBoolean(page.locked, "Conversation locked");
  assertOptionalString(page.nextBeforeSeq, "Conversation cursor");
  if (page.readThroughSeq !== null) {
    assertNativeCounter(page.readThroughSeq, "Read through sequence");
  }
  if (page.readThroughCreatedAtMs !== null) {
    assertSafeCount(page.readThroughCreatedAtMs, "Read through time");
  }
  const messages = array(page.messages, "Conversation messages").map(parseMessage);
  return { revision: page.revision, locked: page.locked, messages, nextBeforeSeq: page.nextBeforeSeq,
    readThroughSeq: page.readThroughSeq, readThroughCreatedAtMs: page.readThroughCreatedAtMs };
}

export function parsePinnedConversationPage(value: unknown): DirectPinnedMessagesResponse {
  const page = record(value, "Pinned conversation page");
  exactKeys(page, ["messages", "nextCursor"], "Pinned conversation page");
  assertOptionalString(page.nextCursor, "Pinned conversation cursor");
  return {
    messages: array(page.messages, "Pinned conversation messages").map(parseMessage),
    nextCursor: page.nextCursor as string | null,
  };
}

function parseMessage(value: unknown): ConversationMessageSnapshot {
  const message = record(value, "Conversation message");
  const present = OPTIONAL_MESSAGE_KEYS.filter((key) =>
    Object.prototype.hasOwnProperty.call(message, key));
  const mentions = present.includes("mentionsMe");
  exactKeys(message, [...MESSAGE_KEYS, ...present], "Conversation message");
  assertClosedValue(message.direction, ["incoming", "outgoing"], "Message direction");
  assertScopedId(message.peerAccountId, "Message peer");
  assertShortId(message.deliveryId, "Message delivery");
  assertScopedId(message.packetId, "Message packet");
  assertSafeCount(message.createdAtMs, "Message creation time");
  assertSafeCount(message.admittedAtMs, "Message admission time");
  assertNativeCounter(message.archiveSeq, "Message archive sequence");
  if (typeof message.text !== "string") throw new BridgeValidationError("Message text is invalid");
  if (mentions) assertBoolean(message.mentionsMe, "Message mention");
  assertNonEmptyString(message.pageCursor, "Message page cursor");
  if (message.editedAtMs !== null)
    assertSafeCount(message.editedAtMs, "Message edit time");
  assertBoolean(message.unreadable, "Unreadable message");
  const replyTo = message.replyTo === null ? null : parseReply(message.replyTo);
  const attachments = array(message.attachments, "Message attachments").map(parseDmAttachment);
  for (const value of array(message.reactions, "Message reactions")) {
    const reaction = record(value, "Message reaction");
    exactKeys(reaction, ["emoji", "count", "reactedByMe"], "Message reaction");
    assertNonEmptyString(reaction.emoji, "Reaction emoji");
    assertSafeCount(reaction.count, "Reaction count");
    assertBoolean(reaction.reactedByMe, "Local reaction");
  }
  if (message.pinned !== undefined) assertBoolean(message.pinned, "Message pinned marker");
  if (message.pinnedAtMs !== undefined) assertSafeCount(message.pinnedAtMs, "Pin time");
  if (message.pinnedByMe !== undefined) assertBoolean(message.pinnedByMe, "Pin author");
  if (message.friendCopy !== undefined) assertBoolean(message.friendCopy, "Friend copy mark");
  const poll = message.poll === undefined || message.poll === null ? null : parseScopedPoll(message.poll);
  return {
    ...message,
    replyTo,
    attachments,
    pinned: message.pinned === true,
    friendCopy: message.friendCopy === true,
    ...(message.poll === undefined ? {} : { poll }),
  } as unknown as ConversationMessageSnapshot;
}

function parseReply(value: unknown): ConversationReplySnapshot {
  const reply = record(value, "Message reply");
  exactKeys(reply, ["deliveryId", "state", "authorAccountId", "excerpt", "mentionsReader"],
    "Message reply");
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
