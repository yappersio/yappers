import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, exactKeys, record } from "./scopedValidation";

// The signed sticker pack catalog (`src-tauri/src/sticker_catalog`). The
// renderer asks for the list only on a person's action or an enabled daily
// check; the host verifies the signature, every bound and every file hash.

/** A pack's title in every language the catalog shipped; `en` is required. */
export type CatalogText = Record<string, string>;

export interface StickerCatalogPack {
  id: string;
  version: string;
  title: CatalogText;
  author: string;
  license: string;
  cover: string;
  stickerCount: number;
  totalSize: number;
}

export interface StickerCatalog {
  packs: StickerCatalogPack[];
  catalogSha256: string;
  keyFingerprint: string;
}

/** One sticker the host stored from a catalog pack. */
export interface CatalogInstalledSticker {
  stickerId: string;
  title: string;
  keywords: string[];
  width: number;
  height: number;
  encodedBytes: number;
}

export interface StickerCatalogInstall {
  id: string;
  version: string;
  title: CatalogText;
  author: string;
  license: string;
  stickers: CatalogInstalledSticker[];
}

const PACK_ID = /^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const STICKER_ID = /^[0-9a-f]{64}$/u;

function text(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function count(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function localized(value: unknown, field: string): CatalogText {
  const body = record(value, field);
  const kept: CatalogText = {};
  for (const [language, entry] of Object.entries(body)) {
    if (typeof entry !== "string" || entry.length === 0) {
      throw new BridgeValidationError(`${field} is invalid`);
    }
    kept[language] = entry;
  }
  if (typeof kept.en !== "string") throw new BridgeValidationError(`${field} has no en`);
  return kept;
}

function parsePack(value: unknown): StickerCatalogPack {
  const pack = record(value, "Sticker catalog pack");
  exactKeys(
    pack,
    ["id", "version", "title", "author", "license", "cover", "stickerCount", "totalSize"],
    "Sticker catalog pack",
  );
  if (typeof pack.id !== "string" || !PACK_ID.test(pack.id)) {
    throw new BridgeValidationError("Sticker catalog pack id is invalid");
  }
  return {
    id: pack.id,
    version: text(pack.version, "Sticker catalog pack version"),
    title: localized(pack.title, "Sticker catalog pack title"),
    author: text(pack.author, "Sticker catalog pack author"),
    license: text(pack.license, "Sticker catalog pack license"),
    cover: text(pack.cover, "Sticker catalog pack cover"),
    stickerCount: count(pack.stickerCount, "Sticker catalog pack stickerCount"),
    totalSize: count(pack.totalSize, "Sticker catalog pack totalSize"),
  };
}

function parseInstalledSticker(value: unknown): CatalogInstalledSticker {
  const sticker = record(value, "Sticker catalog file");
  exactKeys(
    sticker,
    ["stickerId", "title", "keywords", "width", "height", "encodedBytes"],
    "Sticker catalog file",
  );
  if (typeof sticker.stickerId !== "string" || !STICKER_ID.test(sticker.stickerId)) {
    throw new BridgeValidationError("Sticker catalog file id is invalid");
  }
  const keywords = array(sticker.keywords, "Sticker catalog file keywords");
  if (keywords.some((keyword) => typeof keyword !== "string")) {
    throw new BridgeValidationError("Sticker catalog file keywords are invalid");
  }
  return {
    stickerId: sticker.stickerId,
    title: typeof sticker.title === "string" ? sticker.title : "",
    keywords: keywords as string[],
    width: count(sticker.width, "Sticker catalog file width"),
    height: count(sticker.height, "Sticker catalog file height"),
    encodedBytes: count(sticker.encodedBytes, "Sticker catalog file encodedBytes"),
  };
}

/**
 * Fetch and verify the catalog. Without `acknowledgeIp` an account that never
 * answered the privacy notice is refused before any request leaves the device.
 */
export async function stickerCatalogFetch(acknowledgeIp: boolean): Promise<StickerCatalog> {
  const dto = record(
    await invoke<unknown>("sticker_catalog_fetch", { request: { acknowledgeIp } }),
    "Sticker catalog",
  );
  exactKeys(dto, ["packs", "catalogSha256", "keyFingerprint"], "Sticker catalog");
  if (typeof dto.catalogSha256 !== "string" || !SHA256.test(dto.catalogSha256)) {
    throw new BridgeValidationError("Sticker catalog sha256 is invalid");
  }
  return {
    packs: array(dto.packs, "Sticker catalog packs").map(parsePack),
    catalogSha256: dto.catalogSha256,
    keyFingerprint: text(dto.keyFingerprint, "Sticker catalog key fingerprint"),
  };
}

/** One catalog pack's cover bytes, verified by the host. */
export async function stickerCatalogCover(packId: string): Promise<Uint8Array> {
  const value = await invoke<ArrayBuffer>("sticker_catalog_cover", { packId });
  if (!(value instanceof ArrayBuffer)) throw new BridgeValidationError("sticker_catalog_cover");
  return new Uint8Array(value);
}

/** Download a pack and store its stickers; the host verified every hash. */
export async function stickerCatalogInstall(packId: string): Promise<StickerCatalogInstall> {
  const dto = record(
    await invoke<unknown>("sticker_catalog_install", { packId }),
    "Sticker catalog install",
  );
  exactKeys(dto, ["id", "version", "title", "author", "license", "stickers"], "Sticker catalog install");
  if (typeof dto.id !== "string" || !PACK_ID.test(dto.id)) {
    throw new BridgeValidationError("Sticker catalog install id is invalid");
  }
  return {
    id: dto.id,
    version: text(dto.version, "Sticker catalog install version"),
    title: localized(dto.title, "Sticker catalog install title"),
    author: text(dto.author, "Sticker catalog install author"),
    license: text(dto.license, "Sticker catalog install license"),
    stickers: array(dto.stickers, "Sticker catalog install stickers").map(parseInstalledSticker),
  };
}
