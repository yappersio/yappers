import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertScopedId, exactKeys, record } from "./scopedValidation";

// Personal stickers, the Space sticker pack and the Space's GIPHY rating
// (test round 1, GIFs, design slices D5, D8 and D2). The commands and their
// state methods live in `src-tauri/src/scoped_expressions_commands.rs` and
// `src-tauri/src/state/scoped_expressions.rs`; every response is flat.

export interface ExpressionsSticker {
  stickerId: string;
  title: string;
  width: number;
  height: number;
  encodedBytes: number;
}

export interface ScopedStickerPackItem {
  messageId: string;
  createOperationId: string;
  originOperationId: string;
  title: string;
  width: number;
  height: number;
  stickerId: string;
  createdAtMs: number;
}

export interface ScopedExpressionsList {
  enabled: boolean;
  maxItems: number;
  items: ScopedStickerPackItem[];
}

export type StickerSendInput =
  | { kind: "personal"; stickerId: string; title: string }
  | { kind: "space"; packItem: string };

/** Imports the picture the user picks; `null` when the picker was cancelled. */
export function expressionsImport(): Promise<ExpressionsSticker | null> {
  return invoke<unknown>("expressions_import").then((value) => {
    if (value === null) return null;
    return parseSticker(value, "expressions_import");
  });
}

/**
 * Stores one sticker of a pack bundled with the app so it sends like a
 * personal sticker; the host refuses bytes that are not already canonical.
 */
export function expressionsStoreBuiltin(bytes: Uint8Array): Promise<ExpressionsSticker> {
  return invoke<unknown>("expressions_store_builtin", { bytes: Array.from(bytes) }).then((value) =>
    parseSticker(value, "expressions_store_builtin"));
}

export function expressionsDelete(stickerId: string): Promise<void> {
  return invoke("expressions_delete", { stickerId });
}

/** One personal sticker's canonical WebP. */
export function expressionsStickerBytes(stickerId: string): Promise<Uint8Array> {
  return invoke<number[]>("expressions_sticker_bytes", { stickerId }).then((value) => {
    if (!Array.isArray(value)) throw new BridgeValidationError("expressions_sticker_bytes");
    return Uint8Array.from(value);
  });
}

export function scopedSendSticker(
  spaceId: string,
  channelId: string,
  sticker: StickerSendInput,
  replyTo: string | null,
): Promise<{ messageId: string; operationId: string }> {
  return invoke<{ messageId: string; operationId: string }>("scoped_send_sticker", {
    spaceId,
    channelId,
    sticker,
    replyTo,
  });
}

/**
 * One Space sticker message's WebP (review H2): the host refuses it unless its
 * bytes hash to the marker's sticker id and fit its bounds.
 */
export function scopedStickerBytes(
  spaceId: string,
  channelId: string,
  createOperationId: string,
): Promise<Uint8Array> {
  return invoke<number[]>("scoped_sticker_bytes", { spaceId, channelId, createOperationId })
    .then((value) => {
      if (!Array.isArray(value)) throw new BridgeValidationError("scoped_sticker_bytes");
      return Uint8Array.from(value);
    });
}

export function scopedExpressionsList(spaceId: string): Promise<ScopedExpressionsList> {
  return invoke<unknown>("scoped_expressions_list", { spaceId }).then(parseList);
}

/** One Space pack item's canonical WebP. */
export function scopedExpressionsItemBytes(
  spaceId: string,
  packItem: string,
): Promise<Uint8Array> {
  return invoke<number[]>("scoped_expressions_item_bytes", { spaceId, packItem }).then((value) => {
    if (!Array.isArray(value)) throw new BridgeValidationError("scoped_expressions_item_bytes");
    return Uint8Array.from(value);
  });
}

export function scopedExpressionsAdd(
  spaceId: string,
  stickerId: string,
  title: string,
): Promise<{ messageId: string; operationId: string }> {
  return invoke("scoped_expressions_add", { spaceId, stickerId, title });
}

export function scopedExpressionsRemove(spaceId: string, packItem: string): Promise<string> {
  return invoke<string>("scoped_expressions_remove", { spaceId, packItem });
}

export function scopedGiphyRating(spaceId: string): Promise<"g" | "pg" | "pg-13"> {
  return invoke<unknown>("scoped_giphy_rating", { spaceId }).then((value) => {
    const body = record(value, "scoped_giphy_rating");
    exactKeys(body, ["rating"], "scoped_giphy_rating");
    if (body.rating !== "g" && body.rating !== "pg" && body.rating !== "pg-13") {
      throw new BridgeValidationError("scoped_giphy_rating");
    }
    return body.rating;
  });
}

export function scopedGiphyRatingSet(spaceId: string, rating: "g" | "pg" | "pg-13"): Promise<string> {
  return invoke<string>("scoped_giphy_rating_set", { spaceId, rating });
}

function parseSticker(value: unknown, command: string): ExpressionsSticker {
  const body = record(value, command);
  exactKeys(body, ["stickerId", "title", "width", "height", "encodedBytes"], command);
  assertScopedId(body.stickerId, `${command}.stickerId`);
  return {
    stickerId: body.stickerId,
    title: typeof body.title === "string" ? body.title : "",
    width: typeof body.width === "number" ? body.width : 0,
    height: typeof body.height === "number" ? body.height : 0,
    encodedBytes: typeof body.encodedBytes === "number" ? body.encodedBytes : 0,
  };
}

function parseList(value: unknown): ScopedExpressionsList {
  const body = record(value, "scoped_expressions_list");
  exactKeys(body, ["enabled", "maxItems", "items"], "scoped_expressions_list");
  assertBoolean(body.enabled, "scoped_expressions_list.enabled");
  const items = array(body.items, "scoped_expressions_list.items").map((entry) => {
    const item = record(entry, "scoped_expressions_list.item");
    exactKeys(
      item,
      [
        "messageId",
        "createOperationId",
        "originOperationId",
        "title",
        "width",
        "height",
        "stickerId",
        "createdAtMs",
      ],
      "scoped_expressions_list.item",
    );
    assertScopedId(item.messageId, "scoped_expressions_list.messageId");
    assertScopedId(item.createOperationId, "scoped_expressions_list.createOperationId");
    assertScopedId(item.originOperationId, "scoped_expressions_list.originOperationId");
    assertScopedId(item.stickerId, "scoped_expressions_list.stickerId");
    return {
      messageId: item.messageId,
      createOperationId: item.createOperationId,
      originOperationId: item.originOperationId,
      title: typeof item.title === "string" ? item.title : "",
      width: typeof item.width === "number" ? item.width : 0,
      height: typeof item.height === "number" ? item.height : 0,
      stickerId: item.stickerId,
      createdAtMs: typeof item.createdAtMs === "number" ? item.createdAtMs : 0,
    };
  });
  return {
    enabled: body.enabled,
    maxItems: typeof body.maxItems === "number" ? body.maxItems : 0,
    items,
  };
}
