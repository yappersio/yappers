// Channel messages, search and attachments for the scoped preview backend:
// `scoped_channel_messages`, `scoped_send_message`, `scoped_edit_message`,
// `scoped_delete_message`, `scoped_mark_channel_read`,
// `scoped_search_messages`, the three `scoped_*_attachment(s)` commands and
// the protocol-agnostic attachment selection the composer picks with
// (`pick_space_attachments` and its two siblings). No file is ever read or
// written: a pick hands back canned files, a fetch flips an attachment's
// state, and an export names a destination.

import { base64UrlFromHex, hexCursor, parseHexCursor } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";
import { CIPHERTEXT_OVERHEAD_BYTES, channelModeFor } from "./scoped-state.mjs";

const MAX_PAGE_LIMIT = 200;
/** How long a sent message stays "sent" before a device of another account holds it. */
const DELIVERY_DELAY_MS = 1_500;
const SELECTION_LIFETIME_MS = 15 * 60_000;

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
      blockedAuthor: false,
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
        messages: channel.messages.slice(start, end).reverse(),
        nextCursor: start > 0 ? hexCursor(start) : null,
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
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("delete") };
    },
    scoped_mark_channel_read(args) {
      const { space, channel } = readableTextChannel(args);
      channel.unreadCount = 0;
      return { spaceId: space.spaceId, channelId: channel.channelId };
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
        results: matches.slice(offset, offset + limit),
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
