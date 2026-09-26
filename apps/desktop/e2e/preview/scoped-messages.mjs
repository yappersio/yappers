// Channel messages, search, reactions, pins and attachments for the scoped
// preview backend: `scoped_channel_messages`, `scoped_send_message`,
// `scoped_edit_message`, `scoped_delete_message`, `scoped_mark_channel_read`,
// `scoped_search_messages`, `scoped_set_reaction`, `scoped_message_reactors`,
// `scoped_pin_message`, `scoped_unpin_message`, `scoped_pinned_messages`, the
// three `scoped_*_attachment(s)` commands and the protocol-agnostic
// attachment selection the composer picks with (`pick_space_attachments` and
// its two siblings). No file is ever read or written: a pick hands back
// canned files, a fetch flips an attachment's state, and an export names a
// destination.

import { base64UrlFromHex, hexCursor, parseHexCursor } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";
import {
  CIPHERTEXT_OVERHEAD_BYTES,
  channelModeFor,
  publicMessageView,
} from "./scoped-state.mjs";

const MAX_PAGE_LIMIT = 200;
/** How long a sent message stays "sent" before a device of another account holds it. */
const DELIVERY_DELAY_MS = 1_500;
const SELECTION_LIFETIME_MS = 15 * 60_000;
/** `at most 20 chips` on one message (backend-dto-contract.md). */
const MAX_REACTION_CHIPS = 20;
/** `scoped_message_reactors`'s own cap, tighter than a page's `MAX_PAGE_LIMIT`. */
const MAX_REACTORS = 100;
/** A reaction emoji is at most this many UTF-8 bytes (one grapheme cluster). */
const REACTION_EMOJI_MAX_BYTES = 64;
/** `scoped_pinned_messages` answers at most this many, newest first. */
const MAX_PINNED_MESSAGES = 50;

/** What the next pick "chooses", in turn. */
const PICKED_FILES = [
  [
    { fileName: "tokyo-tower-at-dusk.jpg", sizeBytes: "2904113" },
    { fileName: "train-tickets.pdf", sizeBytes: "88410" },
  ],
  [{ fileName: "packing-list.txt", sizeBytes: "1204" }],
];

const MEDIA_TYPES = {
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  png: "image/png",
  gif: "image/gif",
  pdf: "application/pdf",
  txt: "text/plain",
  md: "text/markdown",
};

function mediaTypeOf(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  return MEDIA_TYPES[extension] ?? "application/octet-stream";
}

/** Case- and accent-folded text, as the backend's search matches it. */
function fold(text) {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/gu, "")
    .replace(/\u0131/gu, "i")
    .toLowerCase();
}

function clampLimit(limit) {
  return Number.isInteger(limit) ? Math.min(Math.max(limit, 1), MAX_PAGE_LIMIT) : 50;
}

export function messageHandlers(context) {
  const { state } = context;
  let picks = 0;

  /** A text channel the local account reads, in a Space it is a member of. */
  function readableTextChannel(args) {
    const space = context.memberSpace(args.spaceId);
    const channel = context.channel(space, args.channelId);
    const mode = channelModeFor(space, channel, context.localAccountId());
    if (mode === null) refuse("scoped_no_channel_access");
    if (channel.channelType !== "text") refuse("scoped_rejected");
    return { space, channel, mode };
  }

  function writableTextChannel(args) {
    const target = readableTextChannel(args);
    if (target.mode !== "read_write") refuse("scoped_rejected");
    context.requirePermission(target.space, "send_message");
    return target;
  }

  function findMessage(channel, createOperationId) {
    const message = channel.messages.find(
      (candidate) => candidate.createOperationId === createOperationId,
    );
    if (message === undefined) refuse("scoped_not_found");
    return message;
  }

  /** The reaction and pin commands key by `messageId`, not `createOperationId`. */
  function findMessageById(channel, messageId) {
    const message = channel.messages.find((candidate) => candidate.messageId === messageId);
    if (message === undefined) refuse("scoped_not_found");
    return message;
  }

  function appendMessage(space, channel, text, attachments) {
    const message = {
      messageId: context.nextId("message"),
      createOperationId: context.nextId("operation"),
      authorAccountId: context.localAccountId(),
      authorDeviceId: context.localDeviceId(),
      createdAtMs: Date.now(),
      edited: false,
      content: { kind: "available", text, attachments },
      delivery: "sent",
      reactions: [],
      pinned: false,
    };
    channel.messages.push(message);
    context.invalidate(scope.channel(space.spaceId, channel.channelId));
    if (!context.offline) {
      context.later(() => {
        message.delivery = "delivered";
        context.invalidate(scope.channel(space.spaceId, channel.channelId));
      }, DELIVERY_DELAY_MS);
    }
    return { messageId: message.messageId, operationId: message.createOperationId };
  }

  function findSelection(args) {
    const selection = state.selections.get(args.selectionToken);
    if (
      selection === undefined ||
      selection.spaceId !== args.spaceId ||
      selection.channelId !== args.channelId
    ) {
      refuse("space_attachment_selection_invalid");
    }
    return selection;
  }

  function selectionView(selection) {
    return {
      selectionToken: selection.selectionToken,
      files: selection.files.map((file) => ({ ...file })),
      expiresAtMs: selection.expiresAtMs,
      generation: selection.generation,
    };
  }

  function findAttachment(args) {
    const { space, channel } = readableTextChannel(args);
    const message = findMessage(channel, args.createOperationId);
    const attachment =
      message.content.kind === "available"
        ? message.content.attachments.find(
            (candidate) => candidate.originOperationId === args.originOperationId,
          )
        : undefined;
    if (attachment === undefined) refuse("scoped_not_found");
    return { space, channel, message, attachment };
  }

  return {
    scoped_channel_messages(args) {
      const { channel } = readableTextChannel(args);
      const limit = clampLimit(args.limit);
      let end = channel.messages.length;
      if (args.before !== null && args.before !== undefined) {
        const offset = parseHexCursor(args.before);
        if (offset === null || offset > channel.messages.length) refuse("scoped_invalid_input");
        end = offset;
      }
      const start = Math.max(0, end - limit);
      return {
        messages: channel.messages.slice(start, end).reverse().map(publicMessageView),
        nextCursor: start > 0 ? hexCursor(start) : null,
      };
    },
    // Not folded into `scoped_channel_messages`/`scoped_search_messages`
    // themselves (`ScopedMessageDto.reactions`/`.pinned`, planned): today's
    // frozen `parseScopedMessage` (scopedMessageDto.ts) is strict about its
    // keys, so a caller that wants them fetches this alongside either one
    // and matches rows by `messageId`.
    scoped_channel_message_marks(args) {
      const { channel } = readableTextChannel(args);
      return {
        marks: channel.messages.map((message) => ({
          messageId: message.messageId,
          reactions: message.reactions.map((reaction) => ({ ...reaction })),
          pinned: message.pinned,
        })),
      };
    },
    scoped_send_message(args) {
      const { space, channel } = writableTextChannel(args);
      if (typeof args.text !== "string" || args.text.trim().length === 0) {
        refuse("scoped_invalid_input");
      }
      return appendMessage(space, channel, args.text, []);
    },
    scoped_edit_message(args) {
      const { space, channel } = writableTextChannel(args);
      const message = findMessage(channel, args.createOperationId);
      if (message.authorAccountId !== context.localAccountId()) refuse("scoped_rejected");
      if (message.content.kind !== "available") refuse("scoped_rejected");
      if (typeof args.text !== "string" || args.text.trim().length === 0) {
        refuse("scoped_invalid_input");
      }
      message.content.text = args.text;
      message.edited = true;
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { messageId: message.messageId, operationId: context.nextId("edit") };
    },
    scoped_delete_message(args) {
      const { space, channel } = readableTextChannel(args);
      const message = findMessage(channel, args.createOperationId);
      if (message.authorAccountId !== context.localAccountId()) {
        context.requirePermission(space, "delete_others_messages");
      }
      message.content = { kind: "deleted" };
      message.edited = false;
      // A deleted message has no reactions (backend-dto-contract.md) and
      // cannot stay pinned: there is nothing left to show for either.
      message.reactions = [];
      message.pinned = false;
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("delete") };
    },
    scoped_mark_channel_read(args) {
      const { space, channel } = readableTextChannel(args);
      channel.unreadCount = 0;
      return { spaceId: space.spaceId, channelId: channel.channelId };
    },
    scoped_set_reaction(args) {
      const { space, channel } = readableTextChannel(args);
      // `add_reactions` is on by default for any member who can read the
      // channel (backend-dto-contract.md), including a read-only
      // announcement reader: unconditional here, not a gated permission
      // (see `ALL_PERMISSIONS`'s own note, scoped-state.mjs).
      const message = findMessageById(channel, args.messageId);
      if (message.content.kind === "deleted") refuse("scoped_rejected");
      if (
        typeof args.emoji !== "string" ||
        args.emoji.length === 0 ||
        new TextEncoder().encode(args.emoji).byteLength > REACTION_EMOJI_MAX_BYTES
      ) {
        refuse("scoped_invalid_input");
      }
      if (typeof args.present !== "boolean") refuse("scoped_invalid_input");
      const existing = message.reactions.find((reaction) => reaction.emoji === args.emoji);
      if (args.present) {
        if (existing !== undefined) {
          if (!existing.reactedByMe) {
            existing.reactedByMe = true;
            existing.count += 1;
          }
        } else if (message.reactions.length < MAX_REACTION_CHIPS) {
          // Pushed, never sorted: chips stay ordered by first reaction.
          message.reactions.push({ emoji: args.emoji, count: 1, reactedByMe: true });
        }
      } else if (existing !== undefined && existing.reactedByMe) {
        existing.reactedByMe = false;
        existing.count -= 1;
        if (existing.count <= 0) {
          message.reactions = message.reactions.filter((reaction) => reaction !== existing);
        }
      }
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("reaction") };
    },
    scoped_message_reactors(args) {
      const { space, channel } = readableTextChannel(args);
      const message = findMessageById(channel, args.messageId);
      const reaction = message.reactions.find((candidate) => candidate.emoji === args.emoji);
      if (reaction === undefined) refuse("scoped_not_found");
      const limit = Math.min(clampLimit(args.limit), MAX_REACTORS);
      const local = context.localAccountId();
      // A mock has no real reactor identities to read back: synthesizes
      // `count` distinct member ids deterministically, local account first
      // when it reacted itself, so the count the chip shows is never a lie.
      const pool = space.members
        .map((member) => member.accountId)
        .filter((accountId) => accountId !== local);
      const accountIds = reaction.reactedByMe ? [local] : [];
      for (let index = 0; accountIds.length < reaction.count && index < pool.length; index += 1) {
        accountIds.push(pool[index]);
      }
      return { accountIds: accountIds.slice(0, limit) };
    },
    scoped_pin_message(args) {
      const { space, channel } = readableTextChannel(args);
      context.requirePermission(space, "delete_others_messages");
      const message = findMessageById(channel, args.messageId);
      if (message.content.kind === "deleted") refuse("scoped_rejected");
      message.pinned = true;
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("pin") };
    },
    scoped_unpin_message(args) {
      const { space, channel } = readableTextChannel(args);
      context.requirePermission(space, "delete_others_messages");
      const message = findMessageById(channel, args.messageId);
      message.pinned = false;
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("unpin") };
    },
    scoped_pinned_messages(args) {
      const { channel } = readableTextChannel(args);
      const pinned = channel.messages.filter((message) => message.pinned === true);
      return { messages: pinned.slice(-MAX_PINNED_MESSAGES).reverse() };
    },
    scoped_search_messages(args) {
      const { channel } = readableTextChannel(args);
      if (typeof args.query !== "string" || args.query.trim().length === 0) {
        refuse("scoped_invalid_input");
      }
      const needle = fold(args.query.trim());
      const matches = channel.messages
        .filter(
          (message) =>
            message.content.kind === "available" &&
            message.content.text !== null &&
            fold(message.content.text).includes(needle),
        )
        .reverse();
      const offset =
        args.cursor === null || args.cursor === undefined ? 0 : parseHexCursor(args.cursor);
      if (offset === null) refuse("scoped_invalid_input");
      const limit = clampLimit(args.limit);
      return {
        results: matches.slice(offset, offset + limit).map(publicMessageView),
        nextCursor: offset + limit < matches.length ? hexCursor(offset + limit) : null,
      };
    },
    pick_space_attachments(args) {
      writableTextChannel(args);
      const selectionToken = base64UrlFromHex(context.nextId("selection"));
      const files = PICKED_FILES[picks % PICKED_FILES.length];
      picks += 1;
      const selection = {
        spaceId: args.spaceId,
        channelId: args.channelId,
        selectionToken,
        files: files.map((file) => ({ ...file })),
        expiresAtMs: String(Date.now() + SELECTION_LIFETIME_MS),
        generation: 0,
      };
      state.selections.set(selectionToken, selection);
      return selectionView(selection);
    },
    discard_space_attachment_selection(args) {
      findSelection(args);
      return { discarded: state.selections.delete(args.selectionToken) };
    },
    remove_space_attachment_selection_file(args) {
      const selection = findSelection(args);
      if (
        args.expectedSelectionGeneration !== selection.generation ||
        !Number.isInteger(args.attachmentIndex) ||
        args.attachmentIndex >= selection.files.length
      ) {
        refuse("space_attachment_selection_invalid");
      }
      if (selection.files.length === 1) {
        state.selections.delete(selection.selectionToken);
        return { selection: null };
      }
      selection.files.splice(args.attachmentIndex, 1);
      selection.generation += 1;
      return { selection: selectionView(selection) };
    },
    scoped_send_attachments(args) {
      const { space, channel } = writableTextChannel(args);
      const reference = args.attachmentSelection ?? {};
      const selection = findSelection({ ...args, selectionToken: reference.selectionToken });
      if (reference.generation !== selection.generation) {
        refuse("space_attachment_selection_invalid");
      }
      state.selections.delete(selection.selectionToken);
      const attachments = selection.files.map((file) => {
        const plaintextBytes = Number(file.sizeBytes);
        return {
          originOperationId: context.nextId("attachment"),
          fileName: file.fileName,
          mediaType: mediaTypeOf(file.fileName),
          ciphertextBytes: plaintextBytes + CIPHERTEXT_OVERHEAD_BYTES,
          plaintextBytes,
          state: "available",
        };
      });
      const text = typeof args.text === "string" && args.text.trim().length > 0 ? args.text : null;
      return appendMessage(space, channel, text, attachments);
    },
    scoped_fetch_attachment(args) {
      const { space, channel, message, attachment } = findAttachment(args);
      if (attachment.state === "available") {
        return {
          fetched: true,
          contentId: null,
          ciphertextBlobHash: null,
          ciphertextBytes: null,
          providerAccountId: null,
        };
      }
      if (context.offline) refuse("scoped_network_unavailable");
      attachment.state = "available";
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return {
        fetched: true,
        contentId: context.nextId("content"),
        ciphertextBlobHash: context.nextId("blob"),
        ciphertextBytes: attachment.ciphertextBytes,
        providerAccountId: message.authorAccountId,
      };
    },
    scoped_export_attachment(args) {
      const { attachment } = findAttachment(args);
      if (attachment.state !== "available") refuse("scoped_rejected");
      return {
        destination: `C:\\Users\\Deniz\\Downloads\\${attachment.fileName}`,
        fileBytes: attachment.plaintextBytes,
      };
    },
  };
}
