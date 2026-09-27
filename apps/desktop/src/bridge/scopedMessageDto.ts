// The scoped message shape shared by every scoped surface that returns one
// -- `scoped_channel_messages`/`scoped_send_message`/`scoped_edit_message`
// and `scoped_search_messages` -- mirroring `ScopedMessageDto`/
// `ScopedMessageContentDto`/`ScopedMessageAttachmentDto`/
// `ScopedAttachmentStateDto` in `src-tauri/src/state/scoped_spaces.rs`
// exactly (ADR 0055 plan slice S7b2a), plus that same file's
// `ScopedMessageDeliveryDto` (ADR 0055 plan slice M07e2, owner decision 57),
// `ScopedReactionDto` with the pinned flag (ADR 0055 plan slice S42d) and the
// blocked-author flag (plan slice S40).

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

/** `ScopedAttachmentStateDto` (`#[serde(rename_all = "snake_case")]`, its own convention apart from every other scoped enum's camelCase tag). */
export type ScopedAttachmentState = "available" | "not_downloaded" | "pending" | "invalid";

const SCOPED_ATTACHMENT_STATES: readonly ScopedAttachmentState[] = [
  "available",
  "not_downloaded",
  "pending",
  "invalid",
];

export interface ScopedMessageAttachment {
  originOperationId: string;
  fileName: string;
  mediaType: string;
  ciphertextBytes: number;
  plaintextBytes: number;
  state: ScopedAttachmentState;
}

/**
 * `ScopedMessageContentDto` (`tag = "kind"`, camelCase tag and fields). Only
 * the `available` variant carries fields; the other four are markers for a
 * message this device cannot currently render as text -- see
 * `crates/hub-app/src/scoped_room/projection.rs`'s own doc for what each one
 * means (missing epoch key, content not yet fetched, tombstoned, or an
 * unrecognised payload shape).
 */
export type ScopedMessageContent =
  | { kind: "available"; text: string | null; attachments: ScopedMessageAttachment[] }
  | { kind: "keyPending" }
  | { kind: "contentPending" }
  | { kind: "deleted" }
  | { kind: "malformed" };

/**
 * `ScopedMessageDeliveryDto` (ADR 0055 plan slices M07e1 and M07e2, owner
 * decision 57): the Space double tick. `null` (on `ScopedMessage.delivery`
 * below) is a message another account authored; `"sent"` is the local
 * account's own message once committed on this device; `"delivered"` is
 * once a device of another account is known to hold it. Never a claim that
 * it was read.
 */
export const SCOPED_MESSAGE_DELIVERIES = ["sent", "delivered"] as const;

export type ScopedMessageDelivery = (typeof SCOPED_MESSAGE_DELIVERIES)[number];

/**
 * `ScopedReactionDto` (ADR 0055 plan slice S42d): one emoji's reaction chip
 * on a message -- how many accounts' reactions with it count on this device,
 * and whether the local account's does.
 */
export interface ScopedReaction {
  emoji: string;
  count: number;
  reactedByMe: boolean;
}

/** The most chips one message carries (`MAX_SCOPED_REACTION_CHIPS`). */
const SCOPED_MESSAGE_REACTION_CHIPS = 20;

export interface ScopedMessage {
  messageId: string;
  createOperationId: string;
  authorAccountId: string;
  authorDeviceId: string;
  createdAtMs: number;
  edited: boolean;
  content: ScopedMessageContent;
  delivery: ScopedMessageDelivery | null;
  /** At most 20 chips, in the order each emoji was first presented; none for a deleted message. */
  reactions: ScopedReaction[];
  /** Whether a live pin names the message; never for a deleted one. */
  pinned: boolean;
  /** Whether the local account blocked the author; the content is still there, to collapse. */
  blockedAuthor: boolean;
}

function parseScopedMessageAttachment(value: unknown): ScopedMessageAttachment {
  const attachment = record(value, "Scoped message attachment");
  exactKeys(
    attachment,
    ["originOperationId", "fileName", "mediaType", "ciphertextBytes", "plaintextBytes", "state"],
    "Scoped message attachment",
  );
  assertScopedId(attachment.originOperationId, "originOperationId");
  assertNonEmptyString(attachment.fileName, "Scoped message attachment fileName");
  assertNonEmptyString(attachment.mediaType, "Scoped message attachment mediaType");
  assertSafeCount(attachment.ciphertextBytes, "Scoped message attachment ciphertextBytes");
  assertSafeCount(attachment.plaintextBytes, "Scoped message attachment plaintextBytes");
  assertClosedValue(
    attachment.state,
    SCOPED_ATTACHMENT_STATES,
    "Scoped message attachment state",
  );
  return {
    originOperationId: attachment.originOperationId,
    fileName: attachment.fileName,
    mediaType: attachment.mediaType,
    ciphertextBytes: attachment.ciphertextBytes,
    plaintextBytes: attachment.plaintextBytes,
    state: attachment.state,
  };
}

const SCOPED_MESSAGE_CONTENT_KINDS = [
  "available",
  "keyPending",
  "contentPending",
  "deleted",
  "malformed",
] as const;

function parseScopedMessageContent(value: unknown): ScopedMessageContent {
  const content = record(value, "Scoped message content");
  assertClosedValue(
    content.kind,
    SCOPED_MESSAGE_CONTENT_KINDS,
    "Scoped message content kind",
  );
  if (content.kind !== "available") {
    exactKeys(content, ["kind"], "Scoped message content");
    // `content.kind` is narrowed to the four-member marker subset here, not
    // to one specific literal, so this object does not structurally line up
    // against any single arm of the `ScopedMessageContent` union on its own,
    // and a union target is never a direct `as` target for an unrelated
    // shape -- the `unknown` bridge is required, matching `backend.ts`'s own
    // `parseSpaceMessageAuthoring`'s identical `as unknown as X` precedent
    // for the same "validated but not TS-narrowable to one arm" shape.
    return { kind: content.kind } as unknown as ScopedMessageContent;
  }
  exactKeys(content, ["kind", "text", "attachments"], "Scoped message content");
  // The wire payload's own invariant (`channel_message_payload` in
  // `crates/hub-app/src/scoped_room/mod.rs`) folds an empty caption into
  // `None`/`null`, so a present-but-empty string here is a shape the
  // backend never legitimately sends.
  if (content.text !== null) {
    assertNonEmptyString(content.text, "Scoped message content text");
  }
  const attachments = array(
    content.attachments,
    "Scoped message content attachments",
  ).map(parseScopedMessageAttachment);
  return {
    kind: "available",
    text: content.text as string | null,
    attachments,
  };
}

/** `assertClosedValue` widened to also accept `null` (`ScopedMessage.delivery` is not sent by every author). */
function assertOptionalScopedMessageDelivery(
  value: unknown,
  field: string,
): asserts value is ScopedMessageDelivery | null {
  if (value !== null) assertClosedValue(value, SCOPED_MESSAGE_DELIVERIES, field);
}

function parseScopedReaction(value: unknown): ScopedReaction {
  const reaction = record(value, "Scoped message reaction");
  exactKeys(reaction, ["emoji", "count", "reactedByMe"], "Scoped message reaction");
  assertNonEmptyString(reaction.emoji, "Scoped message reaction emoji");
  assertSafeCount(reaction.count, "Scoped message reaction count", U32_MAX);
  if (reaction.count === 0) throw new Error("Scoped message reaction count is invalid");
  assertBoolean(reaction.reactedByMe, "Scoped message reaction reactedByMe");
  return { emoji: reaction.emoji, count: reaction.count, reactedByMe: reaction.reactedByMe };
}

function parseScopedReactions(value: unknown): ScopedReaction[] {
  const reactions = array(value, "Scoped message reactions").map(parseScopedReaction);
  const emoji = new Set(reactions.map((reaction) => reaction.emoji));
  if (reactions.length > SCOPED_MESSAGE_REACTION_CHIPS || emoji.size !== reactions.length) {
    throw new Error("Scoped message reactions is invalid");
  }
  return reactions;
}

export function parseScopedMessage(value: unknown): ScopedMessage {
  const message = record(value, "Scoped message");
  exactKeys(
    message,
    [
      "messageId",
      "createOperationId",
      "authorAccountId",
      "authorDeviceId",
      "createdAtMs",
      "edited",
      "content",
      "delivery",
      "reactions",
      "pinned",
      "blockedAuthor",
    ],
    "Scoped message",
  );
  assertScopedId(message.messageId, "messageId");
  assertScopedId(message.createOperationId, "createOperationId");
  assertScopedId(message.authorAccountId, "authorAccountId");
  assertScopedId(message.authorDeviceId, "authorDeviceId");
  assertSafeCount(message.createdAtMs, "createdAtMs");
  assertBoolean(message.edited, "edited");
  const content = parseScopedMessageContent(message.content);
  assertOptionalScopedMessageDelivery(message.delivery, "delivery");
  const reactions = parseScopedReactions(message.reactions);
  assertBoolean(message.pinned, "pinned");
  assertBoolean(message.blockedAuthor, "blockedAuthor");
  return {
    messageId: message.messageId,
    createOperationId: message.createOperationId,
    authorAccountId: message.authorAccountId,
    authorDeviceId: message.authorDeviceId,
    createdAtMs: message.createdAtMs,
    edited: message.edited,
    content,
    delivery: message.delivery,
    reactions,
    pinned: message.pinned,
    blockedAuthor: message.blockedAuthor,
  };
}

export function parseScopedMessageArray(value: unknown, field: string): ScopedMessage[] {
  return array(value, field).map(parseScopedMessage);
}
