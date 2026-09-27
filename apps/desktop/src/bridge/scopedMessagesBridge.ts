// Scoped-protocol bridge: channel messages (ADR 0055 plan slice S7b2a).
// Mirrors the `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_spaces.rs` (S7b1a): `scoped_channel_messages`,
// `scoped_send_message`, `scoped_edit_message`, `scoped_delete_message`,
// `scoped_mark_channel_read`, and plan slice S42d's reactions and pins:
// `scoped_set_reaction`, `scoped_message_reactors`, `scoped_pin_message`,
// `scoped_unpin_message` and `scoped_pinned_messages`. A reaction needs
// `add_reactions`; a pin or an unpin needs `delete_others_messages` (the
// backend decides both). Spaces/channels/members and invites are their
// own sibling bridge modules (`scopedSpacesBridge.ts`/
// `scopedInvitesBridge.ts`).
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import { parseScopedMessageArray, type ScopedMessage } from "./scopedMessageDto";
import {
  array,
  assertNonEmptyString,
  assertOptionalScopedCursor,
  assertScopedCursor,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedOperationsResponse,
  record,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
} from "./scopedValidation";

export type { ScopedOperationResponse, ScopedOperationsResponse };

/** The most reactors one `scoped_message_reactors` answer lists (the backend clamps to it). */
export const SCOPED_MESSAGE_REACTORS_MAX = 100;

export interface ScopedMessagePageResponse {
  messages: ScopedMessage[];
  nextCursor: string | null;
}

export interface ScopedMessageSentResponse {
  messageId: string;
  operationId: string;
}

export interface ScopedDeleteMessageResponse {
  operationId: string;
}

export interface ScopedMarkChannelReadResponse {
  spaceId: string;
  channelId: string;
}

/** Who reacted to a message with one emoji: account ids, at most the limit asked for. */
export interface ScopedMessageReactorsResponse {
  accountIds: string[];
}

/** A channel's pinned messages, newest pin first, at most 50, each exactly as a page shows it. */
export interface ScopedPinnedMessagesResponse {
  messages: ScopedMessage[];
}

function parseScopedMessagePageResponse(value: unknown): ScopedMessagePageResponse {
  const response = record(value, "Scoped message page response");
  exactKeys(response, ["messages", "nextCursor"], "Scoped message page response");
  const messages = parseScopedMessageArray(response.messages, "Scoped message page messages");
  if (response.nextCursor !== null) {
    assertScopedCursor(response.nextCursor, "nextCursor");
  }
  return { messages, nextCursor: response.nextCursor as string | null };
}

function parseScopedMessageSentResponse(value: unknown): ScopedMessageSentResponse {
  const response = record(value, "Scoped message sent response");
  exactKeys(response, ["messageId", "operationId"], "Scoped message sent response");
  assertScopedId(response.messageId, "messageId");
  assertScopedId(response.operationId, "operationId");
  return { messageId: response.messageId, operationId: response.operationId };
}

function parseScopedDeleteMessageResponse(value: unknown): ScopedDeleteMessageResponse {
  const response = record(value, "Scoped delete message response");
  exactKeys(response, ["operationId"], "Scoped delete message response");
  assertScopedId(response.operationId, "operationId");
  return { operationId: response.operationId };
}

function parseScopedMarkChannelReadResponse(value: unknown): ScopedMarkChannelReadResponse {
  const response = record(value, "Scoped mark channel read response");
  exactKeys(response, ["spaceId", "channelId"], "Scoped mark channel read response");
  assertScopedId(response.spaceId, "spaceId");
  assertScopedId(response.channelId, "channelId");
  return { spaceId: response.spaceId, channelId: response.channelId };
}

function parseScopedMessageReactorsResponse(value: unknown): ScopedMessageReactorsResponse {
  const response = record(value, "Scoped message reactors response");
  exactKeys(response, ["accountIds"], "Scoped message reactors response");
  const accountIds = array(response.accountIds, "Scoped message reactors accountIds").map((accountId) => {
    assertScopedId(accountId, "accountId");
    return accountId;
  });
  return { accountIds };
}

function parseScopedPinnedMessagesResponse(value: unknown): ScopedPinnedMessagesResponse {
  const response = record(value, "Scoped pinned messages response");
  exactKeys(response, ["messages"], "Scoped pinned messages response");
  return { messages: parseScopedMessageArray(response.messages, "Scoped pinned messages") };
}

export async function scopedChannelMessages(
  spaceId: string,
  channelId: string,
  before: string | null,
  limit: number,
): Promise<ScopedMessagePageResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedCursor(before, "before");
  return invoke<unknown>("scoped_channel_messages", { spaceId, channelId, before, limit }).then(
    parseScopedMessagePageResponse,
  );
}

export async function scopedSendMessage(
  spaceId: string,
  channelId: string,
  text: string,
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_send_message", { spaceId, channelId, text }).then(
    parseScopedMessageSentResponse,
  );
}

export async function scopedEditMessage(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  text: string,
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  return invoke<unknown>("scoped_edit_message", {
    spaceId,
    channelId,
    createOperationId,
    text,
  }).then(parseScopedMessageSentResponse);
}

export async function scopedDeleteMessage(
  spaceId: string,
  channelId: string,
  createOperationId: string,
): Promise<ScopedDeleteMessageResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  return invoke<unknown>("scoped_delete_message", {
    spaceId,
    channelId,
    createOperationId,
  }).then(parseScopedDeleteMessageResponse);
}

export async function scopedMarkChannelRead(
  spaceId: string,
  channelId: string,
  operationId: string,
): Promise<ScopedMarkChannelReadResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(operationId, "operationId");
  return invoke<unknown>("scoped_mark_channel_read", {
    spaceId,
    channelId,
    operationId,
  }).then(parseScopedMarkChannelReadResponse);
}

/** Adds (`present`) or withdraws the local account's reaction with `emoji` to a message. */
export async function scopedSetReaction(
  spaceId: string,
  channelId: string,
  messageId: string,
  emoji: string,
  present: boolean,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  assertNonEmptyString(emoji, "emoji");
  return invoke<unknown>("scoped_set_reaction", { spaceId, channelId, messageId, emoji, present }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedMessageReactors(
  spaceId: string,
  channelId: string,
  messageId: string,
  emoji: string,
  limit: number,
): Promise<ScopedMessageReactorsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  assertNonEmptyString(emoji, "emoji");
  return invoke<unknown>("scoped_message_reactors", { spaceId, channelId, messageId, emoji, limit }).then(
    parseScopedMessageReactorsResponse,
  );
}

export async function scopedPinMessage(
  spaceId: string,
  channelId: string,
  messageId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  return invoke<unknown>("scoped_pin_message", { spaceId, channelId, messageId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedUnpinMessage(
  spaceId: string,
  channelId: string,
  messageId: string,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  return invoke<unknown>("scoped_unpin_message", { spaceId, channelId, messageId }).then(
    parseScopedOperationsResponse,
  );
}

export async function scopedPinnedMessages(
  spaceId: string,
  channelId: string,
): Promise<ScopedPinnedMessagesResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_pinned_messages", { spaceId, channelId }).then(
    parseScopedPinnedMessagesResponse,
  );
}
