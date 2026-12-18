// Personal stickers, the Space pack and the GIPHY rating for the preview
// backend (test round 1, GIFs, D9). Nothing reads or writes a real file: a
// sticker's bytes are a generated PNG, the pack is one canned item, and the
// rating changes in memory. Capture runs never call GIPHY.

import { decodeBinaryArgs } from "./binary-args.mjs";
import { hexId } from "./ids.mjs";
import { previewPng } from "./preview-files.mjs";
import { refuse } from "./scoped-context.mjs";

const PERSONAL_ID = hexId("sticker:preview:wave");
const PACK_MESSAGE_ID = hexId("sticker:preview:pack:message");
const PACK_OPERATION_ID = hexId("sticker:preview:pack:operation");
const PACK_ORIGIN_ID = hexId("sticker:preview:pack:origin");
const PACK_STICKER_ID = hexId("sticker:preview:pack:identity");

function stickerBytes() {
  return Array.from(previewPng("sticker.png", 96, 96));
}

export function expressionsHandlers(context) {
  let rating = "pg-13";
  let sent = 0;
  let stickerStored = false;

  function appendSticker(spaceId, channelId, title, stickerId, packItem) {
    const space = context.space(spaceId);
    const channel = context.channel(space, channelId);
    sent += 1;
    const label = `expressions:${sent}`;
    const attachment = {
      originOperationId: hexId(`attachment:${label}`),
      fileName: "sticker.webp",
      mediaType: "image/webp",
      ciphertextBytes: 12_288 + 1_072,
      plaintextBytes: 12_288,
      state: "available",
    };
    const message = {
      messageId: hexId(`message:${label}`),
      createOperationId: hexId(`operation:${label}`),
      authorAccountId: context.localAccountId(),
      authorDeviceId: context.localDeviceId(),
      createdAtMs: Date.now(),
      edited: false,
      content: {
        kind: "available",
        text: null,
        attachments: [attachment],
        gif: null,
        gifInvalid: false,
        sticker: { title, width: 96, height: 96, stickerId, packItem, pack: null },
      },
      delivery: "sent",
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
      review: null,
      newcomer: false,
      roleMention: false,
    };
    channel.messages = [message, ...(channel.messages ?? [])];
    context.invalidate({ kind: "channel", spaceId, channelId });
    return { messageId: message.messageId, operationId: message.createOperationId };
  }

  return {
    expressions_store_sticker: (args) => {
      const decoded = decodeBinaryArgs(args);
      const preview = decoded.preview === true;
      const created = !stickerStored;
      stickerStored = true;
      return {
        stickerId: PERSONAL_ID,
        title: "",
        width: 160,
        height: 160,
        encodedBytes: decoded.bytes?.length ?? 0,
        created,
        // A preview holds a received-only sticker pending; a confirmed save adopts it.
        pending: preview,
      };
    },
    expressions_delete: () => null,
    // A pack file (the sticker pack maker's zip): the preview reads no zip, so any picked file
    // opens as this canned pack.
    sticker_pack_file_open: () => ({
      token: "preview-pack-file",
      manifest: {
        id: "office-birds",
        title: [["en", "Office birds"]],
        author: "Ann",
        license: "CC-BY-4.0",
        cover: "wave.webp",
        stickers: ["wave", "coffee", "deadline", "party", "nap", "ok"].map((name) => ({ file: `${name}.webp`, title: name, emoji: [] })),
      },
    }),
    sticker_pack_file_sticker: () => stickerBytes(),
    sticker_pack_file_close: () => null,
    expressions_sticker_bytes: () => stickerBytes(),
    scoped_send_sticker: (args) => {
      const sticker = args.sticker;
      if (sticker?.kind === "space") {
        return appendSticker(args.spaceId, args.channelId, "Smiley", PACK_STICKER_ID, sticker.packItem);
      }
      if (sticker?.kind === "personal") {
        return appendSticker(args.spaceId, args.channelId, sticker.title ?? "Sticker", sticker.stickerId, null);
      }
      return refuse("sticker_invalid");
    },
    scoped_expressions_list: () => ({
      enabled: true,
      maxItems: 120,
      items: [
        {
          messageId: PACK_MESSAGE_ID,
          createOperationId: PACK_OPERATION_ID,
          originOperationId: PACK_ORIGIN_ID,
          title: "Smiley",
          width: 96,
          height: 96,
          stickerId: PACK_STICKER_ID,
          createdAtMs: Date.now() - 60_000,
        },
      ],
    }),
    scoped_expressions_item_bytes: () => stickerBytes(),
    scoped_expressions_add: () => ({ messageId: PACK_MESSAGE_ID, operationId: PACK_OPERATION_ID }),
    scoped_expressions_remove: () => hexId("sticker:preview:pack:tombstone"),
    scoped_giphy_rating: () => ({ rating }),
    scoped_giphy_rating_set: (args) => {
      if (!["g", "pg", "pg-13"].includes(args.rating)) return refuse("scoped_invalid_input");
      rating = args.rating;
      return hexId(`sticker:preview:rating:${rating}`);
    },
  };
}
