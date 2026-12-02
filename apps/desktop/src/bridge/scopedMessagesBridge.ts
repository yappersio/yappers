import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: channel messages (ADR 0055 plan slice S7b2a).
// Mirrors the `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_spaces.rs` (S7b1a): `scoped_channel_messages`,
// `scoped_send_message`, `scoped_edit_message`, `scoped_delete_message`,
// `scoped_mark_channel_read`, and plan slice S42d's reactions and pins:
// `scoped_set_reaction`, `scoped_message_reactors`, `scoped_pin_message`,
// `scoped_unpin_message` and `scoped_pinned_messages`. A reaction needs
// `add_reactions`; a pin or an unpin needs `delete_others_messages` (the
// backend decides both). Test round 1, T20: `scoped_send_message` takes the
// message a reply answers, and `scoped_channel_messages_around` loads the
// page holding a replied-to message that is not loaded yet.
// Spaces/channels/members and invites are their own sibling bridge modules
// (`scopedSpacesBridge.ts`/`scopedInvitesBridge.ts`).
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import { isSendRequestId } from "./pendingSendsBridge";
import { parseScopedMessageArray, type ScopedMessage } from "./scopedMessageDto";
import {
  array,
  assertBoolean,
  assertNonEmptyString,
  assertOptionalScopedCursor,
  assertOptionalScopedId,
  assertScopedCursor,
  assertScopedId,
  assertScopedMentions,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedOperationsResponse,
  record,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
} from "./scopedValidation";

export type { ScopedOperationResponse, ScopedOperationsResponse };

export interface ScopedMessagePageResponse {
  messages: ScopedMessage[];
  nextCursor: string | null;
  /** #173: the group is locked and the Locked chats session is closed. */
  locked?: boolean;
  /**
   * B5/P2: the cursor a following `scopedChannelMessagesAfter` starts from: the newest message
   * shown plus the channel's change counter at this read. Absent on an older page.
   */
  afterCursor?: string | null;
}

/**
 * The page of a channel that holds one message (test round 1, T20), newest
 * first: `nextCursor` pages older messages as a page's does, and `hasNewer`
 * says whether messages newer than the page remain -- the newest page is then
 * one plain `scopedChannelMessages(spaceId, channelId, null, limit)` away.
 */
export interface ScopedMessagesAroundResponse {
  messages: ScopedMessage[];
  nextCursor: string | null;
  hasNewer: boolean;
  /** #173: the group is locked and the Locked chats session is closed. */
  locked?: boolean;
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

/** #217: the channels a Space-wide mark-read marked; each reads zero unread now. */
export interface ScopedMarkSpaceReadResponse {
  spaceId: string;
  channelIds: string[];
}

/** Who reacted to a message with one emoji: account ids, at most the limit asked for. */
export interface ScopedMessageReactorsResponse {
  accountIds: string[];
}

/**
 * A page of a channel's pinned messages, newest pin first, each exactly as a page shows it;
 * `nextCursor`, handed back as `before`, lists the older pins.
 */
export interface ScopedPinnedMessagesResponse {
  messages: ScopedMessage[];
  nextCursor: string | null;
}

export function parseScopedMessagePageResponse(value: unknown): ScopedMessagePageResponse {
  const response = record(value, "Scoped message page response");
  const hasAfterCursor = Object.hasOwn(response, "afterCursor");
  const hasGap = Object.hasOwn(response, "gap");
  exactKeys(
    response,
    [
      "messages",
      "nextCursor",
      "locked",
      ...(hasAfterCursor ? ["afterCursor"] : []),
      ...(hasGap ? ["gap"] : []),
    ],
    "Scoped message page response",
  );
  assertBoolean(response.locked, "Scoped message page locked");
  const messages = parseScopedMessageArray(response.messages, "Scoped message page messages");
  if (response.nextCursor !== null) {
    assertScopedCursor(response.nextCursor, "nextCursor");
  }
  if (hasGap && response.gap !== true) {
    throw new BridgeValidationError("Scoped message page response is invalid");
  }
  const afterCursor = response.afterCursor ?? null;
  if (afterCursor !== null) assertScopedCursor(afterCursor, "afterCursor");
  return {
    messages,
    nextCursor: response.nextCursor as string | null,
    locked: response.locked === true,
    ...(afterCursor === null ? {} : { afterCursor }),
  };
}

function parseScopedMessagesAroundResponse(value: unknown): ScopedMessagesAroundResponse {
  const response = record(value, "Scoped messages around response");
  exactKeys(
    response,
    ["messages", "nextCursor", "hasNewer", "locked"],
    "Scoped messages around response",
  );
  assertBoolean(response.locked, "Scoped messages around locked");
  const messages = parseScopedMessageArray(response.messages, "Scoped messages around messages");
  if (response.nextCursor !== null) {
    assertScopedCursor(response.nextCursor, "nextCursor");
  }
  assertBoolean(response.hasNewer, "hasNewer");
  return {
    messages,
    nextCursor: response.nextCursor as string | null,
    hasNewer: response.hasNewer,
    locked: response.locked === true,
  };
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

function parseScopedMarkSpaceReadResponse(value: unknown): ScopedMarkSpaceReadResponse {
  const response = record(value, "Scoped mark space read response");
  exactKeys(response, ["spaceId", "channelIds"], "Scoped mark space read response");
  assertScopedId(response.spaceId, "spaceId");
  const channelIds = array(response.channelIds, "Scoped mark space read channelIds").map(
    (channelId) => {
      assertScopedId(channelId, "channelId");
      return channelId;
    },
  );
  return { spaceId: response.spaceId, channelIds };
}

function parseScopedMessageReactorsResponse(value: unknown): ScopedMessageReactorsResponse {
  const response = record(value, "Scoped message reactors response");
  exactKeys(response, ["accountIds"], "Scoped message reactors response");
  const accountIds = array(response.accountIds, "Scoped message reactors accountIds").map(
    (accountId) => {
      assertScopedId(accountId, "accountId");
      return accountId;
    },
  );
  return { accountIds };
}

function parseScopedPinnedMessagesResponse(value: unknown): ScopedPinnedMessagesResponse {
  const response = record(value, "Scoped pinned messages response");
  exactKeys(response, ["messages", "nextCursor"], "Scoped pinned messages response");
  const messages = parseScopedMessageArray(response.messages, "Scoped pinned messages");
  assertOptionalScopedCursor(response.nextCursor, "nextCursor");
  return { messages, nextCursor: response.nextCursor };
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

/**
 * B5: only the messages of a channel newer than `after`, newest first. `after` is a page's
 * `afterCursor`, handed back unchanged.
 *
 * `gap` is true when the reader must reload the newest page instead: more than `limit` are newer,
 * or the channel changed at or below `after` since that cursor was issued -- an edit, delete,
 * reaction or a late message with an earlier author time, none of which an append-only read can
 * return. The returned `afterCursor` is the reader's next starting point.
 */
export async function scopedChannelMessagesAfter(
  spaceId: string,
  channelId: string,
  after: string,
  limit: number,
): Promise<{ messages: ScopedMessage[]; gap: boolean; afterCursor?: string | null }> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedCursor(after, "after");
  const value = await invoke<unknown>("scoped_channel_messages", { spaceId, channelId, after, limit });
  const response = record(value, "Scoped messages after response");
  const gap = Object.hasOwn(response, "gap");
  const hasAfterCursor = Object.hasOwn(response, "afterCursor");
  exactKeys(
    response,
    [
      "messages",
      "nextCursor",
      "locked",
      ...(hasAfterCursor ? ["afterCursor"] : []),
      ...(gap ? ["gap"] : []),
    ],
    "Scoped messages after response",
  );
  if ((gap && response.gap !== true) || response.nextCursor !== null) {
    throw new BridgeValidationError("Scoped messages after response is invalid");
  }
  const afterCursor = response.afterCursor ?? null;
  if (afterCursor !== null) assertScopedCursor(afterCursor, "afterCursor");
  return {
    messages: parseScopedMessageArray(response.messages, "Scoped messages after"),
    gap,
    ...(afterCursor === null ? {} : { afterCursor }),
  };
}

/**
 * The page of a channel that holds the message `createOperationId` creates
 * (test round 1, T20), for jumping to a replied-to message: at most half of
 * `limit` newer messages, then it and older ones. `scoped_not_found` when
 * the reader's history of the channel shows no such message.
 */
export async function scopedChannelMessagesAround(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  limit: number,
): Promise<ScopedMessagesAroundResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  return invoke<unknown>("scoped_channel_messages_around", {
    spaceId,
    channelId,
    createOperationId,
    limit,
  }).then(parseScopedMessagesAroundResponse);
}

/**
 * Sends `text`; `replyTo`, a message's `createOperationId` in the same
 * channel, makes it a reply (test round 1, T20). A target the backend holds in
 * another channel is `scoped_reply_target_outside_channel`; one it does not
 * hold at all is sent, and reads as missing until it arrives.
 */
export async function scopedSendMessage(
  spaceId: string,
  channelId: string,
  text: string,
  replyTo: string | null = null,
  mentions: readonly string[] = [],
  references: readonly import("../state/sendIntents").SpaceReference[] = [],
  requestId: string | null = null,
  thread: string | null = null,
  forwarded = false,
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedId(replyTo, "replyTo");
  assertOptionalScopedId(thread, "thread");
  // P-PRESENCE-SCALE D4: the accounts the mention picker picked, each told of the message.
  assertScopedMentions(mentions);
  if (requestId !== null && !isSendRequestId(requestId))
    throw new BridgeValidationError("requestId is invalid");
  return invoke<unknown>("scoped_send_message", {
    spaceId,
    channelId,
    text,
    replyTo,
    ...(thread === null ? {} : { thread }),
    ...(mentions.length === 0 ? {} : { mentions: [...mentions] }),
    ...(references.length === 0 ? {} : { references: [...references] }),
    // FE-02: the kept send request this message commits; a request sent already answers with it.
    ...(requestId === null ? {} : { requestId }),
    // Forwarding: the text goes alone, labelled forwarded from another chat.
    ...(forwarded ? { forwarded: true } : {}),
  }).then(parseScopedMessageSentResponse);
}

/** Sends one GIPHY GIF reference as its own Space message. */
export async function scopedSendGif(
  spaceId: string,
  channelId: string,
  gif: import("./backend").GifInput,
  replyTo: string | null = null,
  thread: string | null = null,
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedId(replyTo, "replyTo");
  assertOptionalScopedId(thread, "thread");
  return invoke<unknown>("scoped_send_gif", { spaceId, channelId, gif, replyTo, ...(thread === null ? {} : { thread }) })
    .then(parseScopedMessageSentResponse);
}

export async function scopedEditMessage(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  text: string,
  references: readonly import("../state/sendIntents").SpaceReference[] = [],
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  return invoke<unknown>("scoped_edit_message", {
    spaceId,
    channelId,
    createOperationId,
    text,
    ...(references.length === 0 ? {} : { references: [...references] }),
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

/** #217: "Mark all as read" for a whole Space, in one backend write. */
export async function scopedMarkSpaceRead(spaceId: string): Promise<ScopedMarkSpaceReadResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_mark_space_read", { spaceId }).then(
    parseScopedMarkSpaceReadResponse,
  );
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
  return invoke<unknown>("scoped_set_reaction", {
    spaceId,
    channelId,
    messageId,
    emoji,
    present,
  }).then(parseScopedOperationResponse);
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
  return invoke<unknown>("scoped_message_reactors", {
    spaceId,
    channelId,
    messageId,
    emoji,
    limit,
  }).then(parseScopedMessageReactorsResponse);
}

/** Polls: creates a poll in a Space or group text channel. */
export async function scopedCreatePoll(
  spaceId: string,
  channelId: string,
  question: string,
  options: string[],
  multiple: boolean,
  showVoters: boolean,
  endsAtMs: number | null,
): Promise<ScopedMessageSentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertNonEmptyString(question, "question");
  if (!Array.isArray(options) || options.length < 2 || options.length > 10) {
    throw new BridgeValidationError("Poll options are invalid");
  }
  const texts = options.map((option) => {
    assertNonEmptyString(option, "poll option");
    return option;
  });
  if (new Set(texts).size !== texts.length) {
    throw new BridgeValidationError("Poll options repeat");
  }
  assertBoolean(multiple, "multiple");
  assertBoolean(showVoters, "showVoters");
  if (endsAtMs !== null && (typeof endsAtMs !== "number" || !Number.isSafeInteger(endsAtMs) || endsAtMs <= 0)) {
    throw new BridgeValidationError("Poll end time is invalid");
  }
  return invoke<unknown>("scoped_create_poll", {
    spaceId,
    channelId,
    question,
    options: texts,
    multiple,
    showVoters,
    endsAtMs,
  }).then(parseScopedMessageSentResponse);
}

/** Polls: sets this account's whole current choice set on a poll message, or withdraws it with zero. */
export async function scopedSetPollVote(
  spaceId: string,
  channelId: string,
  messageId: string,
  choices: number,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  if (!Number.isSafeInteger(choices) || choices < 0 || choices > 0b11_1111_1111) {
    throw new BridgeValidationError("Poll choices are invalid");
  }
  return invoke<unknown>("scoped_set_poll_vote", {
    spaceId,
    channelId,
    messageId,
    choices,
  }).then(parseScopedOperationResponse);
}

/** Polls: one page of a poll option's voters. */
export interface ScopedPollVotersResponse {
  accountIds: string[];
  next: string | null;
}

function parseScopedPollVotersResponse(value: unknown): ScopedPollVotersResponse {
  const response = record(value, "Scoped poll voters response");
  exactKeys(response, ["accountIds", "next"], "Scoped poll voters response");
  const accountIds = array(response.accountIds, "Scoped poll voters accountIds").map((accountId) => {
    assertScopedId(accountId, "accountId");
    return accountId;
  });
  if (response.next !== null) assertScopedId(response.next, "next");
  return { accountIds, next: response.next as string | null };
}

export async function scopedPollVoters(
  spaceId: string,
  channelId: string,
  messageId: string,
  option: number,
  cursor: string | null,
  limit: number,
): Promise<ScopedPollVotersResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  if (!Number.isSafeInteger(option) || option < 0 || option > 9) {
    throw new BridgeValidationError("Poll option is invalid");
  }
  if (cursor !== null) assertScopedId(cursor, "cursor");
  if (!Number.isSafeInteger(limit) || limit < 1) {
    throw new BridgeValidationError("Poll voter limit is invalid");
  }
  return invoke<unknown>("scoped_poll_voters", {
    spaceId,
    channelId,
    messageId,
    option,
    cursor,
    limit,
  }).then(parseScopedPollVotersResponse);
}

/** Polls: ends the author's poll early. */
export async function scopedEndPoll(
  spaceId: string,
  channelId: string,
  messageId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(messageId, "messageId");
  return invoke<unknown>("scoped_end_poll", { spaceId, channelId, messageId }).then(
    parseScopedOperationResponse,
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
  before: string | null = null,
): Promise<ScopedPinnedMessagesResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedCursor(before, "before");
  return invoke<unknown>("scoped_pinned_messages", { spaceId, channelId, before }).then(
    parseScopedPinnedMessagesResponse,
  );
}

/** Existing backend cursor, including local read advances derived from sibling-authored posts. */
export async function scopedChannelReadMarker(
  spaceId: string,
  channelId: string,
): Promise<string | null> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  const cursor = await invoke<unknown>("scoped_channel_read_marker", { spaceId, channelId });
  if (cursor === null) return null;
  if (typeof cursor !== "string" || !/^[a-f0-9]{80}$/.test(cursor)) {
    throw new BridgeValidationError("invalid_channel_read_marker");
  }
  return cursor;
}
