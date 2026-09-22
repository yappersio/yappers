// The scoped message shape shared by every scoped surface that returns one
// -- `scoped_channel_messages`/`scoped_send_message`/`scoped_edit_message`
// and `scoped_search_messages` -- mirroring `ScopedMessageDto`/
// `ScopedMessageContentDto`/`ScopedMessageAttachmentDto`/
// `ScopedAttachmentStateDto` in `src-tauri/src/state/scoped_spaces.rs`
// exactly (ADR 0055 plan slice S7b2a).

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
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

export interface ScopedMessage {
  messageId: string;
  createOperationId: string;
  authorAccountId: string;
  authorDeviceId: string;
  createdAtMs: number;
  edited: boolean;
  content: ScopedMessageContent;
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
  return {
    messageId: message.messageId,
    createOperationId: message.createOperationId,
    authorAccountId: message.authorAccountId,
    authorDeviceId: message.authorDeviceId,
    createdAtMs: message.createdAtMs,
    edited: message.edited,
    content,
  };
}

export function parseScopedMessageArray(value: unknown, field: string): ScopedMessage[] {
  return array(value, field).map(parseScopedMessage);
}
