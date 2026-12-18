import { encodeBase64 } from "./base64";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { invoke } from "@tauri-apps/api/core";

import { invokeBinary } from "./binaryBridge";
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

/**
 * A sticker stored through `expressionsStoreSticker`, and whether that store wrote its file. The
 * sticker folder is shared by personal, received, pack and Space stickers: a caller that stores a
 * sticker only for a moment deletes it afterwards only when `created`, or when `pending` (a
 * preview of a file only received messages held, which the delete hands back to them).
 */
export interface StoredSticker extends ExpressionsSticker {
  created: boolean;
  pending: boolean;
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
  | { kind: "personal"; stickerId: string; title: string; packId?: string | null }
  | { kind: "space"; packItem: string };

/**
 * Stores sticker bytes this renderer holds -- a built-in pack's, a received
 * sticker's or a linked pack's converted image -- as a personal sticker,
 * through the host's import pipeline. With `preview` (a look before Save) a
 * file only received messages hold is not made the person's own: a store
 * without `preview` confirms it, a delete cancels it.
 */
export function expressionsStoreSticker(bytes: Uint8Array, options?: { preview?: boolean }): Promise<StoredSticker> {
  return invokeBinary<unknown>("expressions_store_sticker", {
    preview: options?.preview ?? false,
  }, bytes).then((value) => {
    const command = "expressions_store_sticker";
    const body = record(value, command);
    const { created, pending, ...sticker } = body;
    assertBoolean(created, `${command}.created`);
    assertBoolean(pending, `${command}.pending`);
    return { ...parseSticker(sticker, command), created, pending };
  });
}

/** One sticker a public pack is published with. */
export interface PublishSticker {
  stickerId: string;
  title: string;
  keywords: string;
}

/** Signs and stores the manifest of one of this account's packs, making it public. */
export function stickerPackPublish(packId: string, title: string, stickers: PublishSticker[]): Promise<string> {
  return invoke<{ manifestHash: string }>("sticker_pack_publish", { packId, title, stickers })
    .then((value) => value.manifestHash);
}

/** Makes one of this account's packs private again. */
export function stickerPackUnpublish(packId: string): Promise<void> {
  return invoke("sticker_pack_unpublish", { packId });
}

/** A public pack copied into this account: its title, its manifest hash and every sticker. */
export interface CopiedStickerPack {
  title: string;
  manifestHash: string;
  stickers: { sticker: ExpressionsSticker; keywords: string }[];
}

/**
 * Where a received sticker's public pack comes from: its reference, who sent
 * it (a holder worth asking) and the Space it was seen in (whose governance
 * knows the author's devices; never sent to any peer).
 */
export interface StickerPackSource {
  author: string;
  packId: string;
  manifest: string;
  sender: string | null;
  spaceId: string | null;
}

/** The title and size of a public pack, from its verified manifest alone. */
export function stickerPackPreview(source: StickerPackSource): Promise<{ title: string; stickerCount: number }> {
  return invoke("sticker_pack_preview", { source });
}

/**
 * Copies the public pack a received sticker names: the host fetches it from
 * this device, the author's devices or other known holders, and verifies the
 * signed manifest and every sticker by hash.
 */
export function stickerPackCopy(source: StickerPackSource, copyId: string): Promise<CopiedStickerPack> {
  return invoke<CopiedStickerPack>("sticker_pack_copy", { source, copyId });
}

/** How far the pack copy `copyId` is; `null` once it ended. */
export function stickerPackCopyProgress(copyId: string): Promise<{ done: number; total: number } | null> {
  return invoke("sticker_pack_copy_progress", { copyId });
}

/** Stops the pack copy `copyId` on the host, the request in flight included. */
export function stickerPackCopyCancel(copyId: string): Promise<void> {
  return invoke("sticker_pack_copy_cancel", { copyId });
}

/** Forgets a copied public pack: this device stops serving it. */
export function stickerPackForget(manifestHash: string): Promise<void> {
  return invoke("sticker_pack_forget", { manifestHash });
}

/** One sticker a linked pack lists. */
export interface PackLinkSticker {
  file: string;
  title: string;
  emoji: string[];
}

/** What the import dialog previews: the host contacted and the pack's manifest. */
export interface PackLinkPreview {
  host: string;
  manifest: {
    id: string;
    /** `[language, title]` pairs, `en` first when given. */
    title: [string, string][];
    author: string;
    license: string;
    cover: string | null;
    stickers: PackLinkSticker[];
  };
}

/** Fetches the `pack.json` a link names (the host runs the fetch). */
export function stickerPackLinkPreview(link: string): Promise<PackLinkPreview> {
  return invoke<PackLinkPreview>("sticker_pack_link_preview", { link });
}

/** Fetches one image of a linked pack, converted into a canonical sticker. */
export function stickerPackLinkSticker(link: string, file: string): Promise<Uint8Array> {
  return invoke<ArrayBuffer>("sticker_pack_link_sticker", { link, file })
    .then((value) => rawBytes(value, "sticker_pack_link_sticker"));
}

/** A sticker pack zip opened for import: the token its reads name, and its manifest. */
export interface PackFilePreview {
  token: string;
  manifest: PackLinkPreview["manifest"];
}

/**
 * Opens a sticker pack zip (the sticker pack maker's file) for import: the desktop reads it with
 * the link import's rules and answers its manifest. The bytes go as the raw body; on Android, whose
 * webview has no raw body, as one base64 string.
 */
export function stickerPackFileOpen(bytes: Uint8Array): Promise<PackFilePreview> {
  const body = isMobileRuntime() ? { archive: encodeBase64(bytes) } : bytes;
  return invoke<PackFilePreview>("sticker_pack_file_open", body);
}

/** One image of the open pack file, converted into a canonical sticker. */
export function stickerPackFileSticker(token: string, file: string): Promise<Uint8Array> {
  return invoke<ArrayBuffer>("sticker_pack_file_sticker", { token, file })
    .then((value) => rawBytes(value, "sticker_pack_file_sticker"));
}

/** Forgets the open pack file. */
export function stickerPackFileClose(token: string): Promise<void> {
  return invoke("sticker_pack_file_close", { token });
}

export function expressionsDelete(stickerId: string): Promise<void> {
  return invoke("expressions_delete", { stickerId });
}

/** One personal sticker's canonical WebP. */
export function expressionsStickerBytes(stickerId: string): Promise<Uint8Array> {
  return invoke<ArrayBuffer>("expressions_sticker_bytes", { stickerId })
    .then((value) => rawBytes(value, "expressions_sticker_bytes"));
}

export function scopedSendSticker(
  spaceId: string,
  channelId: string,
  sticker: StickerSendInput,
  replyTo: string | null,
  thread: string | null = null,
  forwarded = false,
): Promise<{ messageId: string; operationId: string }> {
  return invoke<{ messageId: string; operationId: string }>("scoped_send_sticker", {
    spaceId,
    channelId,
    sticker,
    replyTo,
    ...(thread === null ? {} : { thread }),
    ...(forwarded ? { forwarded: true } : {}),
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
  return invoke<ArrayBuffer>("scoped_sticker_bytes", { spaceId, channelId, createOperationId })
    .then((value) => rawBytes(value, "scoped_sticker_bytes"));
}

export function scopedExpressionsList(spaceId: string): Promise<ScopedExpressionsList> {
  return invoke<unknown>("scoped_expressions_list", { spaceId }).then(parseList);
}

/** One Space pack item's canonical WebP. */
export function scopedExpressionsItemBytes(
  spaceId: string,
  packItem: string,
): Promise<Uint8Array> {
  return invoke<ArrayBuffer>("scoped_expressions_item_bytes", { spaceId, packItem })
    .then((value) => rawBytes(value, "scoped_expressions_item_bytes"));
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

/** A raw `tauri::ipc::Response` reaches the webview as an `ArrayBuffer` and nothing else. */
function rawBytes(value: unknown, command: string): Uint8Array {
  if (!(value instanceof ArrayBuffer)) throw new BridgeValidationError(command);
  return new Uint8Array(value);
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
