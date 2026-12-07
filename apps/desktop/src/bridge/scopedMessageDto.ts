import {
  SCOPED_AUTOMOD_REASONS,
  type ScopedAutoModReason,
} from "./scopedAutoModBridge";
import { BridgeValidationError } from "./commandErrors";
import type { StickerPackRef } from "./backend";
// The scoped message shape shared by every scoped surface that returns one
// -- `scoped_channel_messages`/`scoped_send_message`/`scoped_edit_message`
// and `scoped_search_messages` -- mirroring `ScopedMessageDto`/
// `ScopedMessageContentDto`/`ScopedMessageAttachmentDto`/
// `ScopedAttachmentStateDto` in `src-tauri/src/state/scoped_spaces.rs`
// exactly (ADR 0055 plan slice S7b2a), plus that same file's
// `ScopedMessageDeliveryDto` (ADR 0055 plan slice M07e2, owner decision 57),
// `ScopedReactionDto` with the pinned flag (ADR 0055 plan slice S42d), the
// blocked-author flag (plan slice S40), the reply reference,
// `ScopedMessageReplyDto` (test round 1, T20), and why a message waits for
// review, `ScopedMessageReviewDto` (test round 1, T34).

import { parseBotRich, type BotRich } from "./scopedBotMessagesBridge";
import { parseScopedThreadSummary, type ScopedThreadSummary } from "./scopedThreadDto";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertOptionalScopedId,
  assertOptionalString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

/**
 * `ScopedAttachmentStateDto` (`#[serde(rename_all = "snake_case")]`, its own convention apart from every other scoped enum's camelCase tag).
 * `waiting` is `not_downloaded` with no holder able to serve it yet: the backend fetches it again on its own.
 */
export type ScopedAttachmentState = "available" | "not_downloaded" | "waiting" | "pending" | "invalid";

const SCOPED_ATTACHMENT_STATES: readonly ScopedAttachmentState[] = [
  "available",
  "not_downloaded",
  "waiting",
  "pending",
  "invalid",
];

/**
 * `ScopedAttachmentWaitDto` (#212): a `waiting` file's progress. `receivedBytes` of
 * `ciphertextBytes` are held, verified, as of its last try ("Paused, X of Y MB"); `retrying` while
 * the backend tries it again now ("Retrying"). The file is not playable until it is `available`.
 */
export interface ScopedAttachmentWait {
  receivedBytes: number;
  retrying: boolean;
}

export interface ScopedMessageAttachment {
  originOperationId: string;
  fileName: string;
  mediaType: string;
  ciphertextBytes: number;
  plaintextBytes: number;
  state: ScopedAttachmentState;
  /** Set exactly while `state` is `waiting`; optimistic own-send rows may leave it out. */
  wait?: ScopedAttachmentWait | null;
}

/**
 * `ScopedMessageContentDto` (`tag = "kind"`, camelCase tag and fields). Only
 * the `available` variant carries fields; the other four are markers for a
 * message this device cannot currently render as text -- see
 * `crates/hub-app/src/scoped_room/projection.rs`'s own doc for what each one
 * means (missing epoch key, content not yet fetched, tombstoned, or an
 * unrecognised payload shape).
 */
export interface ScopedMessageGif {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

export interface ScopedMessageSticker {
  title: string;
  width: number;
  height: number;
  stickerId: string;
  packItem: string | null;
  /** The public pack the sender sent it from, when they attached one. */
  pack: StickerPackRef | null;
}

export type ScopedMessageContent =
  | {
      kind: "available";
      text: string | null;
      attachments: ScopedMessageAttachment[];
      gif?: ScopedMessageGif | null;
      gifInvalid?: boolean;
      sticker?: ScopedMessageSticker | null;
    }
  | { kind: "keyPending" }
  | { kind: "contentPending" }
  | { kind: "deleted" }
  | { kind: "malformed" }
  /** Forward behaviour: a newer Yappers wrote it; it shows after an update. */
  | { kind: "needsNewerVersion" }
  | { kind: "locked" };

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

/**
 * `ScopedReplyStateDto` (`#[serde(rename_all = "snake_case")]`, test round 1,
 * T20): how the message a reply answers stands on this device. `missing` is
 * "Original message unavailable": not held here, in another channel, hidden
 * by the reader's history, or not decryptable yet.
 */
export const SCOPED_REPLY_STATES = ["available", "deleted", "missing"] as const;

export type ScopedReplyState = (typeof SCOPED_REPLY_STATES)[number];

/** `REPLY_EXCERPT_CHARS` (`crates/hub-app/src/message_history.rs`): an excerpt's length bound. */
export const SCOPED_REPLY_EXCERPT_CHARS = 120;

/**
 * `ScopedMessageReplyDto` (test round 1, T20): the message a reply answers,
 * resolved afresh on every read, so an edit or delete of it shows on the
 * reply's next read. `targetOperationId` is the target's
 * `createOperationId`, what `scopedChannelMessagesAround` jumps to.
 * `authorAccountId`/`authorDisplayName` (the member list's name, `null`
 * until one is held) are set unless the target is `missing`; `excerpt` --
 * the first line of its current text, at most 120 characters, empty for an
 * attachment-only message -- and `hasAttachments` only while `available`.
 * `mentionsReader`: the local account wrote the target and someone else the
 * reply, so the reply mentions it (a notification pings it, as on Discord).
 */
export interface ScopedMessageReply {
  targetOperationId: string;
  state: ScopedReplyState;
  authorAccountId: string | null;
  authorDisplayName: string | null;
  excerpt: string | null;
  hasAttachments: boolean;
  mentionsReader: boolean;
  /** `gif` or `sticker` when the answered message is an expression. */
  expression?: "gif" | "sticker" | null;
  /** The command the answered message runs: a bot's reply shows "<invoker> used /<command>". */
  command?: string;
}

/**
 * `ScopedMessageReviewDto` (test round 1, T34): why a message waits for review
 * under the Space's word filter. Only its author and members who hold
 * `moderate_messages` are shown such a message. `revisionOperationId` is the
 * revision held -- the create, or the edit whose text is current -- which
 * `scopedApproveMessage` names; `entries` the word-filter entries that hold
 * it, by label (`spam`, `salak*`, or a built-in list's word), at least one;
 * `expiresAtMs` when it is gone for everyone unless approved.
 */
export interface ScopedMessageReview {
  revisionOperationId: string;
  entries: string[];
  reasons: ScopedAutoModReason[];
  expiresAtMs: number;
}

/** One option of a poll card: its text, how many counted voters chose it, and whether this reader did. */
export interface ScopedPollOption {
  text: string;
  count: number;
  chosen: boolean;
}

/**
 * Polls: a marked message's card, as `ScopedPollDto` in
 * `src-tauri/src/state/scoped_spaces.rs`. `myChoices` is this reader's whole
 * current choice set, bit `i` for option `i`; `endsAtMs` is the author's
 * scheduled end and `endedAtMs` the author's early end, each `null` when
 * absent. `canVote` and `canEnd` are the backend's standing checks.
 */
export interface ScopedPoll {
  question: string;
  options: ScopedPollOption[];
  multiple: boolean;
  showVoters: boolean;
  endsAtMs: number | null;
  endedAtMs: number | null;
  totalVotes: number;
  myChoices: number;
  canVote: boolean;
  canEnd: boolean;
}

/** `POLL_OPTIONS` (`crates/hub-core/src/direct_message.rs`): the most options a poll holds. */
const SCOPED_POLL_OPTIONS = 10;
/** `POLL_CHOICE_BITS`: the low ten bits name options. */
const SCOPED_POLL_CHOICE_BITS = (1 << SCOPED_POLL_OPTIONS) - 1;

export function parseScopedPoll(value: unknown): ScopedPoll {
  const poll = record(value, "Scoped poll");
  exactKeys(
    poll,
    [
      "question",
      "options",
      "multiple",
      "showVoters",
      "endsAtMs",
      "endedAtMs",
      "totalVotes",
      "myChoices",
      "canVote",
      "canEnd",
    ],
    "Scoped poll",
  );
  assertNonEmptyString(poll.question, "Scoped poll question");
  assertBoolean(poll.multiple, "Scoped poll multiple");
  assertBoolean(poll.showVoters, "Scoped poll show voters");
  assertBoolean(poll.canVote, "Scoped poll can vote");
  assertBoolean(poll.canEnd, "Scoped poll can end");
  assertSafeCount(poll.totalVotes, "Scoped poll total votes");
  if (!Number.isSafeInteger(poll.myChoices) || (poll.myChoices as number) < 0
    || ((poll.myChoices as number) & ~SCOPED_POLL_CHOICE_BITS) !== 0) {
    throw new BridgeValidationError("Scoped poll myChoices is invalid");
  }
  for (const [field, time] of [["endsAtMs", poll.endsAtMs], ["endedAtMs", poll.endedAtMs]] as const) {
    if (time !== null && (typeof time !== "number" || !Number.isSafeInteger(time) || time <= 0)) {
      throw new BridgeValidationError(`Scoped poll ${field} is invalid`);
    }
  }
  const options = array(poll.options, "Scoped poll options").map((value) => {
    const option = record(value, "Scoped poll option");
    exactKeys(option, ["text", "count", "chosen"], "Scoped poll option");
    assertNonEmptyString(option.text, "Scoped poll option text");
    assertSafeCount(option.count, "Scoped poll option count");
    assertBoolean(option.chosen, "Scoped poll option chosen");
    return { text: option.text, count: option.count, chosen: option.chosen };
  });
  if (options.length < 2 || options.length > SCOPED_POLL_OPTIONS) {
    throw new BridgeValidationError("Scoped poll options count is invalid");
  }
  if (new Set(options.map((option) => option.text)).size !== options.length) {
    throw new BridgeValidationError("Scoped poll options repeat");
  }
  options.forEach((option, index) => {
    if (option.chosen !== (((poll.myChoices as number) & (1 << index)) !== 0)) {
      throw new BridgeValidationError("Scoped poll option choice does not match myChoices");
    }
  });
  return {
    question: poll.question,
    options,
    multiple: poll.multiple,
    showVoters: poll.showVoters,
    endsAtMs: poll.endsAtMs as number | null,
    endedAtMs: poll.endedAtMs as number | null,
    totalVotes: poll.totalVotes,
    myChoices: poll.myChoices as number,
    canVote: poll.canVote,
    canEnd: poll.canEnd,
  };
}

export interface ScopedMessage {
  messageId: string;
  createOperationId: string;
  authorAccountId: string;
  authorDeviceId: string;
  createdAtMs: number;
  /** When this device first stored it, on its own clock ("Received"); null when not known. */
  receivedAtMs?: number | null;
  /** ADR 0066: this device received it after it already knew its author's removal. */
  arrivedAfterRemoval?: boolean;
  edited: boolean;
  content: ScopedMessageContent;
  delivery: ScopedMessageDelivery | null;
  /** At most 20 chips, in the order each emoji was first presented; none for a deleted message. */
  reactions: ScopedReaction[];
  /** Polls: the card for a marked message whose definition this device holds. */
  poll?: ScopedPoll | null;
  /** Whether a live pin names the message; never for a deleted one. */
  pinned: boolean;
  /** Whether the local account blocked the author; the content is still there, to collapse. */
  blockedAuthor: boolean;
  /** The message this one answers, `null` for one that answers nothing. */
  replyTo: ScopedMessageReply | null;
  /**
   * Why the message waits for review, `null` for one that does not. Every
   * parsed message carries it; a row made on this device before the backend
   * answered (the send queue's own) may leave it out.
   */
  review?: ScopedMessageReview | null;
  /**
   * Whether the author was a newcomer on probation when it sent the message (6e E3): its links
   * show as plain text, its attachments load only when asked, and its mentions notify nobody.
   * Every parsed message carries it; the send queue's own rows may leave it out.
   */
  newcomer?: boolean;
  /** Set on backend projections; optimistic own-send rows may omit it. */
  roleMention?: boolean;
  /** #173: the host says this message mentions the local account; kept on a locked page. */
  mentionsMe?: boolean;
  /** #220: stable references, spans in UTF-16 units of the shown text; absent when none. */
  references?: ScopedMessageReference[];
  /** The thread this message is in; absent for a channel message. */
  threadId?: string;
  /** Present on an anchor message that has a thread, and on a standalone thread's first message. */
  thread?: ScopedThreadSummary;
  /** The slash command this message runs: the bot it is for and the command; absent otherwise. */
  botCommand?: ScopedBotCommandRef;
  /** A bot's embeds and component rows; drawn only for an author whose card marks it a bot. */
  botRich?: BotRich;
  /** The author forwarded this message from another chat; absent when not. */
  forwarded?: boolean;
  /** The preview the sender embedded for a link in the text; absent when none. */
  linkPreview?: LinkPreview;
  /** The sender-made posters of this message's videos, as pairs of its attachment indexes. */
  videoPosters?: VideoPosterPair[];
}

/** A video and its poster, the indexes of two of one message's attachments. */
export interface VideoPosterPair {
  video: number;
  poster: number;
}

/** A message's `videoPosters`, strictly: a non-empty list of exact pairs of byte-sized indexes. */
export function parseVideoPosters(value: unknown): VideoPosterPair[] {
  const pairs = array(value, "Message video posters");
  if (pairs.length === 0 || pairs.length > 8) throw new BridgeValidationError("Message video posters are invalid");
  return pairs.map((entry) => {
    const pair = record(entry, "Message video poster");
    exactKeys(pair, ["video", "poster"], "Message video poster");
    for (const index of [pair.video, pair.poster]) {
      if (!Number.isInteger(index) || (index as number) < 0 || (index as number) > 255) {
        throw new BridgeValidationError("Message video poster index is invalid");
      }
    }
    return { video: pair.video as number, poster: pair.poster as number };
  });
}

/** The longest text a message's `linkPreview` carries, in UTF-16 units (`LinkPreview`). */
const LINK_PREVIEW_URL_MAX = 480;
const LINK_PREVIEW_TITLE_MAX = 160;
const LINK_PREVIEW_DESCRIPTION_MAX = 240;
const LINK_PREVIEW_SITE_NAME_MAX = 48;

/**
 * The preview the sender embedded in a message (Signal model, built when the message is sent). All of it is sender content:
 * `thumbnail` indexes the message's own `attachments`, the small `image/webp` that is the
 * preview's picture and belongs inside the card, not in the attachment list.
 */
export interface LinkPreview {
  url: string;
  title?: string;
  description?: string;
  siteName?: string;
  thumbnail?: number;
}

function assertBoundedText(value: unknown, label: string, max: number): asserts value is string {
  if (typeof value !== "string" || value.length > max) {
    throw new BridgeValidationError(`${label} is invalid`);
  }
}

/** A message's `linkPreview`, strictly: exact keys, bounded text, an http(s) address. */
export function parseLinkPreview(value: unknown): LinkPreview {
  const preview = record(value, "Message link preview");
  const optional = ["title", "description", "siteName", "thumbnail"].filter((key) =>
    Object.prototype.hasOwnProperty.call(preview, key));
  exactKeys(preview, ["url", ...optional], "Message link preview");
  const { url, title, description, siteName, thumbnail } = preview;
  assertBoundedText(url, "Link preview url", LINK_PREVIEW_URL_MAX);
  let protocol: string;
  try {
    protocol = new URL(url).protocol;
  } catch {
    throw new BridgeValidationError("Link preview url is invalid");
  }
  if (protocol !== "http:" && protocol !== "https:") {
    throw new BridgeValidationError("Link preview url is invalid");
  }
  if (title !== undefined) assertBoundedText(title, "Link preview title", LINK_PREVIEW_TITLE_MAX);
  if (description !== undefined) {
    assertBoundedText(description, "Link preview description", LINK_PREVIEW_DESCRIPTION_MAX);
  }
  if (siteName !== undefined) {
    assertBoundedText(siteName, "Link preview siteName", LINK_PREVIEW_SITE_NAME_MAX);
  }
  if (thumbnail !== undefined &&
      (!Number.isInteger(thumbnail) || (thumbnail as number) < 0 || (thumbnail as number) > 255)) {
    throw new BridgeValidationError("Link preview thumbnail is invalid");
  }
  return {
    url,
    ...(title === undefined ? {} : { title }),
    ...(description === undefined ? {} : { description }),
    ...(siteName === undefined ? {} : { siteName }),
    ...(thumbnail === undefined ? {} : { thumbnail: thumbnail as number }),
  };
}

/** A slash command a message runs (docs/design/bot-accounts.md). */
export interface ScopedBotCommandRef {
  bot: string;
  name: string;
}

/** A command or option name: 1 to 32 of `[a-z0-9_-]`. */
export const BOT_COMMAND_NAME = /^[a-z0-9_-]{1,32}$/u;

function parseScopedBotCommandRef(value: unknown): ScopedBotCommandRef {
  const command = record(value, "Scoped bot command");
  exactKeys(command, ["bot", "name"], "Scoped bot command");
  assertScopedId(command.bot, "botCommand bot");
  if (typeof command.name !== "string" || !BOT_COMMAND_NAME.test(command.name)) {
    throw new BridgeValidationError("Scoped bot command name is invalid");
  }
  return { bot: command.bot, name: command.name };
}

export interface ScopedMessageReference {
  start: number;
  end: number;
  kind: "channel" | "unknownChannel" | "member" | "role" | "unknownRole";
  id?: string;
  channelType?: "text" | "voice";
  named?: boolean;
}

export function parseScopedMessageAttachment(value: unknown): ScopedMessageAttachment {
  const attachment = record(value, "Scoped message attachment");
  exactKeys(
    attachment,
    // The backend always sends `wait`; fixtures and preview mocks made before it may leave it out.
    [
      "originOperationId",
      "fileName",
      "mediaType",
      "ciphertextBytes",
      "plaintextBytes",
      "state",
      ...(Object.prototype.hasOwnProperty.call(attachment, "wait") ? ["wait"] : []),
    ],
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
    wait: parseScopedAttachmentWait(attachment.wait, attachment.state, attachment.ciphertextBytes),
  };
}

function parseScopedAttachmentWait(
  value: unknown,
  state: ScopedAttachmentState,
  ciphertextBytes: number,
): ScopedAttachmentWait | null {
  const context = "Scoped message attachment wait";
  if (value === null || value === undefined) return null;
  if (state !== "waiting") throw new BridgeValidationError(`${context} is set while not waiting`);
  const wait = record(value, context);
  exactKeys(wait, ["receivedBytes", "retrying"], context);
  assertSafeCount(wait.receivedBytes, `${context} receivedBytes`);
  assertBoolean(wait.retrying, `${context} retrying`);
  if (wait.receivedBytes > ciphertextBytes) {
    throw new BridgeValidationError(`${context} receivedBytes exceeds ciphertextBytes`);
  }
  return { receivedBytes: wait.receivedBytes, retrying: wait.retrying };
}

const SCOPED_MESSAGE_CONTENT_KINDS = [
  "available",
  "keyPending",
  "contentPending",
  "deleted",
  "malformed",
  "needsNewerVersion",
  "locked",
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
  exactKeys(
    content,
    ["kind", "text", "attachments", "gif", "gifInvalid", "sticker"],
    "Scoped message content",
  );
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
  assertBoolean(content.gifInvalid, "Scoped message content gifInvalid");
  return {
    kind: "available",
    text: content.text as string | null,
    attachments,
    gif: content.gif === null ? null : parseScopedMessageGif(content.gif),
    gifInvalid: content.gifInvalid,
    sticker: content.sticker === null ? null : parseScopedMessageSticker(content.sticker),
  };
}

function parseScopedMessageGif(value: unknown): ScopedMessageGif {
  const gif = record(value, "Scoped message GIF");
  exactKeys(gif, ["id", "title", "animatedUrl", "stillUrl", "width", "height"], "Scoped message GIF");
  assertNonEmptyString(gif.id, "Scoped message GIF id");
  if (typeof gif.title !== "string" || typeof gif.animatedUrl !== "string"
    || typeof gif.stillUrl !== "string") {
    throw new BridgeValidationError("Scoped message GIF is invalid");
  }
  assertSafeCount(gif.width, "Scoped message GIF width");
  assertSafeCount(gif.height, "Scoped message GIF height");
  return gif as unknown as ScopedMessageGif;
}

function parseScopedMessageSticker(value: unknown): ScopedMessageSticker {
  const sticker = record(value, "Scoped message sticker");
  exactKeys(sticker, ["title", "width", "height", "stickerId", "packItem", "pack"],
    "Scoped message sticker");
  parseStickerPackRef(sticker.pack, "Scoped message sticker pack");
  if (typeof sticker.title !== "string") {
    throw new BridgeValidationError("Scoped message sticker title is invalid");
  }
  assertSafeCount(sticker.width, "Scoped message sticker width");
  assertSafeCount(sticker.height, "Scoped message sticker height");
  assertScopedId(sticker.stickerId, "Scoped message sticker id");
  assertOptionalScopedId(sticker.packItem, "Scoped message sticker pack item");
  return sticker as unknown as ScopedMessageSticker;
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
  if (reaction.count === 0) throw new BridgeValidationError("Scoped message reaction count is invalid");
  assertBoolean(reaction.reactedByMe, "Scoped message reaction reactedByMe");
  return { emoji: reaction.emoji, count: reaction.count, reactedByMe: reaction.reactedByMe };
}

function parseScopedReactions(value: unknown): ScopedReaction[] {
  const reactions = array(value, "Scoped message reactions").map(parseScopedReaction);
  const emoji = new Set(reactions.map((reaction) => reaction.emoji));
  if (reactions.length > SCOPED_MESSAGE_REACTION_CHIPS || emoji.size !== reactions.length) {
    throw new BridgeValidationError("Scoped message reactions is invalid");
  }
  return reactions;
}

function parseScopedMessageReply(value: unknown): ScopedMessageReply {
  const reply = record(value, "Scoped message reply");
  exactKeys(
    reply,
    [
      "targetOperationId",
      "state",
      "authorAccountId",
      "authorDisplayName",
      "excerpt",
      "hasAttachments",
      "mentionsReader",
      "expression",
      ...(Object.prototype.hasOwnProperty.call(reply, "command") ? ["command"] : []),
    ],
    "Scoped message reply",
  );
  if (reply.command !== undefined
    && (typeof reply.command !== "string" || !BOT_COMMAND_NAME.test(reply.command))) {
    throw new BridgeValidationError("Scoped message reply command is invalid");
  }
  assertScopedId(reply.targetOperationId, "replyTo targetOperationId");
  assertClosedValue(reply.state, SCOPED_REPLY_STATES, "replyTo state");
  assertOptionalScopedId(reply.authorAccountId, "replyTo authorAccountId");
  assertOptionalString(reply.authorDisplayName, "replyTo authorDisplayName");
  assertOptionalString(reply.excerpt, "replyTo excerpt");
  assertBoolean(reply.hasAttachments, "replyTo hasAttachments");
  assertBoolean(reply.mentionsReader, "replyTo mentionsReader");
  if (reply.expression !== null) {
    assertClosedValue(reply.expression, ["gif", "sticker"], "replyTo expression");
  }
  const known = reply.state !== "missing";
  const available = reply.state === "available";
  if (
    (reply.authorAccountId !== null) !== known ||
    (!known && (reply.authorDisplayName !== null || reply.mentionsReader)) ||
    (reply.excerpt !== null) !== available ||
    (reply.excerpt !== null && [...reply.excerpt].length > SCOPED_REPLY_EXCERPT_CHARS) ||
    (!available && reply.hasAttachments)
  ) {
    throw new BridgeValidationError("Scoped message reply is invalid");
  }
  return {
    targetOperationId: reply.targetOperationId,
    state: reply.state,
    authorAccountId: reply.authorAccountId,
    authorDisplayName: reply.authorDisplayName,
    excerpt: reply.excerpt,
    hasAttachments: reply.hasAttachments,
    mentionsReader: reply.mentionsReader,
    expression: reply.expression as "gif" | "sticker" | null,
    ...(reply.command === undefined ? {} : { command: reply.command as string }),
  };
}

function parseScopedMessageReview(value: unknown): ScopedMessageReview {
  const review = record(value, "Scoped message review");
  exactKeys(
    review,
    ["revisionOperationId", "entries", "reasons", "expiresAtMs"],
    "Scoped message review",
  );
  assertScopedId(review.revisionOperationId, "review revisionOperationId");
  const entries = array(review.entries, "Scoped message review entries").map((entry) => {
    assertNonEmptyString(entry, "Scoped message review entry");
    return entry;
  });
  const reasons = array(review.reasons, "Scoped message review reasons").map((reason) => {
    assertClosedValue(reason, SCOPED_AUTOMOD_REASONS, "Scoped message review reason");
    return reason;
  });
  if (entries.length === 0 && reasons.length === 0) {
    throw new BridgeValidationError("Scoped message review is invalid");
  }
  assertSafeCount(review.expiresAtMs, "review expiresAtMs");
  return {
    revisionOperationId: review.revisionOperationId,
    entries,
    reasons,
    expiresAtMs: review.expiresAtMs,
  };
}

export function parseScopedMessage(value: unknown): ScopedMessage {
  const message = record(value, "Scoped message");
  const received = Object.prototype.hasOwnProperty.call(message, "receivedAtMs");
  const mentions = Object.prototype.hasOwnProperty.call(message, "mentionsMe");
  exactKeys(
    message,
    [
      ...(received ? ["receivedAtMs"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "arrivedAfterRemoval") ? ["arrivedAfterRemoval"] : []),
      "messageId",
      "createOperationId",
      "authorAccountId",
      "authorDeviceId",
      "createdAtMs",
      "edited",
      "content",
      "delivery",
      "reactions",
      ...(Object.prototype.hasOwnProperty.call(message, "poll") ? ["poll"] : []),
      "pinned",
      "blockedAuthor",
      "replyTo",
      "review",
      "newcomer",
      "roleMention",
      ...(mentions ? ["mentionsMe"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "references") ? ["references"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "threadId") ? ["threadId"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "thread") ? ["thread"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "botCommand") ? ["botCommand"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "botRich") ? ["botRich"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "forwarded") ? ["forwarded"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "linkPreview") ? ["linkPreview"] : []),
      ...(Object.prototype.hasOwnProperty.call(message, "videoPosters") ? ["videoPosters"] : []),
    ],
    "Scoped message",
  );
  assertScopedId(message.messageId, "messageId");
  assertScopedId(message.createOperationId, "createOperationId");
  assertScopedId(message.authorAccountId, "authorAccountId");
  assertScopedId(message.authorDeviceId, "authorDeviceId");
  assertSafeCount(message.createdAtMs, "createdAtMs");
  let receivedAtMs: number | null = null;
  if (message.receivedAtMs !== undefined && message.receivedAtMs !== null) {
    assertSafeCount(message.receivedAtMs, "receivedAtMs");
    receivedAtMs = message.receivedAtMs;
  }
  const arrivedAfterRemoval = message.arrivedAfterRemoval === undefined ? false : message.arrivedAfterRemoval;
  assertBoolean(arrivedAfterRemoval, "arrivedAfterRemoval");
  assertBoolean(message.edited, "edited");
  const content = parseScopedMessageContent(message.content);
  assertOptionalScopedMessageDelivery(message.delivery, "delivery");
  const reactions = parseScopedReactions(message.reactions);
  const poll = message.poll === undefined || message.poll === null
    ? null
    : parseScopedPoll(message.poll);
  assertBoolean(message.pinned, "pinned");
  assertBoolean(message.blockedAuthor, "blockedAuthor");
  assertBoolean(message.newcomer, "newcomer");
  assertBoolean(message.roleMention, "roleMention");
  if (mentions) assertBoolean(message.mentionsMe, "mentionsMe");
  const references = message.references === undefined
    ? []
    : array(message.references, "Scoped message references").map(parseScopedMessageReference);
  const replyTo = message.replyTo === null ? null : parseScopedMessageReply(message.replyTo);
  const review = message.review === null ? null : parseScopedMessageReview(message.review);
  if (message.threadId !== undefined) assertScopedId(message.threadId, "threadId");
  const thread = message.thread === undefined ? undefined : parseScopedThreadSummary(message.thread);
  const botCommand = message.botCommand === undefined ? undefined : parseScopedBotCommandRef(message.botCommand);
  if (message.forwarded !== undefined) assertBoolean(message.forwarded, "forwarded");
  const linkPreview = message.linkPreview === undefined ? undefined : parseLinkPreview(message.linkPreview);
  const videoPosters = message.videoPosters === undefined ? undefined : parseVideoPosters(message.videoPosters);
  // A bot's cards and buttons that do not read are left out; the message itself stays.
  let botRich: BotRich | undefined;
  try {
    botRich = message.botRich === undefined ? undefined : parseBotRich(message.botRich);
  } catch {
    botRich = undefined;
  }
  return {
    messageId: message.messageId,
    createOperationId: message.createOperationId,
    authorAccountId: message.authorAccountId,
    authorDeviceId: message.authorDeviceId,
    createdAtMs: message.createdAtMs,
    // Native always sends the key (null before a local receive); payloads without it stay without.
    ...(received ? { receivedAtMs } : {}),
    ...(arrivedAfterRemoval ? { arrivedAfterRemoval: true } : {}),
    edited: message.edited,
    content,
    delivery: message.delivery,
    reactions,
    ...(message.poll === undefined ? {} : { poll }),
    pinned: message.pinned,
    blockedAuthor: message.blockedAuthor,
    replyTo,
    review,
    newcomer: message.newcomer,
    roleMention: message.roleMention,
    ...(mentions ? { mentionsMe: message.mentionsMe === true } : {}),
    ...(references.length > 0 ? { references } : {}),
    ...(message.threadId === undefined ? {} : { threadId: message.threadId as string }),
    ...(thread === undefined ? {} : { thread }),
    ...(botCommand === undefined ? {} : { botCommand }),
    ...(botRich === undefined ? {} : { botRich }),
    ...(message.forwarded === true ? { forwarded: true } : {}),
    ...(linkPreview === undefined ? {} : { linkPreview }),
    ...(videoPosters === undefined ? {} : { videoPosters }),
  };
}

function parseScopedMessageReference(value: unknown): ScopedMessageReference {
  const reference = record(value, "Scoped message reference");
  exactKeys(
    reference,
    [
      "start",
      "end",
      "kind",
      ...("id" in reference ? ["id"] : []),
      ...("channelType" in reference ? ["channelType"] : []),
      ...("named" in reference ? ["named"] : []),
    ],
    "Scoped message reference",
  );
  assertSafeCount(reference.start, "Reference start");
  assertSafeCount(reference.end, "Reference end");
  assertClosedValue(
    reference.kind,
    ["channel", "unknownChannel", "member", "role", "unknownRole"],
    "Reference kind",
  );
  if (reference.id !== undefined) assertNonEmptyString(reference.id, "Reference id");
  if (reference.channelType !== undefined) {
    // Plan slice S1: a text reference to an app room carries its type too.
    assertClosedValue(reference.channelType, ["text", "voice", "app"], "Reference channel type");
  }
  if (reference.named !== undefined) assertBoolean(reference.named, "Reference named");
  return reference as unknown as ScopedMessageReference;
}

export function parseScopedMessageArray(value: unknown, field: string): ScopedMessage[] {
  return array(value, field).map(parseScopedMessage);
}

/** A sticker's public pack reference, or `null`: three hex ids. */
export function parseStickerPackRef(value: unknown, context: string): void {
  if (value === null || value === undefined) return;
  const pack = record(value, context);
  exactKeys(pack, ["author", "packId", "manifest"], context);
  assertScopedId(pack.author, `${context} author`);
  assertScopedId(pack.manifest, `${context} manifest`);
  if (typeof pack.packId !== "string" || !/^[0-9a-f]{32}$/u.test(pack.packId)) {
    throw new BridgeValidationError(`${context} pack id is invalid`);
  }
}
