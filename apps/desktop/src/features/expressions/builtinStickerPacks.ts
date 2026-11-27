import { expressionsStoreSticker } from "../../bridge/scopedExpressionsBridge";
import { supportedLocales, type Locale } from "../../i18n/locale";

// The sticker packs bundled with the app (no server, works offline): one
// folder per pack under `src/assets/stickers/<pack-id>/`, a `pack.json` and
// its WebP files. A built-in sticker is sent like any personal sticker: its
// bytes are stored once in the account's sticker folder (the host checks
// they are already canonical) and the message carries them as an ordinary
// sticker, so receivers need nothing new. `builtinStickerPacks.test.ts` holds
// every bundled pack to the sticker bounds at build time.

/** The languages every pack title is given in: the app's own. */
export const PACK_LOCALES = supportedLocales;

export interface BuiltinSticker {
  packId: string;
  file: string;
  /** The title a sent sticker carries, as the pack names it. */
  title: string;
  /** Emoji the search matches, in any language. */
  emoji: string[];
}

/** The pack format this build reads (`docs/design/sticker-packs.md`). */
export const STICKER_PACK_FORMAT_VERSION = 1;

export interface BuiltinStickerPack {
  id: string;
  title: Record<Locale, string>;
  author: string;
  license: string;
  /** Placeholder art, to be replaced before it means anything. */
  placeholder: boolean;
  stickers: BuiltinSticker[];
}

const PACK_ID = /^[a-z0-9][a-z0-9-]{0,47}$/u;
const FILE = /^[a-z0-9][a-z0-9-]{0,47}\.webp$/u;
const TITLE_BYTES = 64;

/** Why `value` is not a valid `pack.json` for folder `folder`, or the pack. */
export function parseStickerPack(folder: string, value: unknown): BuiltinStickerPack | string {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return "not an object";
  const body = value as Record<string, unknown>;
  // Version 1, or none; unknown fields are ignored (the format is frozen at the tag).
  if (body.version !== undefined && body.version !== STICKER_PACK_FORMAT_VERSION) {
    return typeof body.version === "number" && body.version > STICKER_PACK_FORMAT_VERSION
      ? "needs a newer version"
      : "version is not 1";
  }
  if (typeof body.id !== "string" || !PACK_ID.test(body.id)) return "id is not a lowercase slug";
  if (body.id !== folder) return `id ${body.id} is not its folder ${folder}`;
  const titles = body.title;
  if (typeof titles !== "object" || titles === null) return "title is not a per-language object";
  const title = {} as BuiltinStickerPack["title"];
  for (const locale of PACK_LOCALES) {
    const text = (titles as Record<string, unknown>)[locale];
    if (typeof text !== "string" || text.trim() === "") return `title has no ${locale}`;
    title[locale] = text;
  }
  if (typeof body.author !== "string" || body.author.trim() === "") return "author is missing";
  if (typeof body.license !== "string" || body.license.trim() === "") return "license is missing";
  if (body.placeholder !== undefined && typeof body.placeholder !== "boolean") return "placeholder is not a boolean";
  if (!Array.isArray(body.stickers) || body.stickers.length === 0) return "stickers is empty";
  if (body.stickers.length > 120) return "more than 120 stickers";
  const stickers: BuiltinSticker[] = [];
  const files = new Set<string>();
  for (const [index, entry] of body.stickers.entries()) {
    if (typeof entry !== "object" || entry === null) return `sticker ${index} is not an object`;
    const sticker = entry as Record<string, unknown>;
    if (typeof sticker.file !== "string" || !FILE.test(sticker.file)) return `sticker ${index} file is not a .webp slug`;
    if (files.has(sticker.file)) return `sticker ${sticker.file} is listed twice`;
    files.add(sticker.file);
    if (typeof sticker.title !== "string" || sticker.title.trim() === ""
      || new TextEncoder().encode(sticker.title).length > TITLE_BYTES
      || /\p{Cc}/u.test(sticker.title)) {
      return `sticker ${sticker.file} title is empty, over ${TITLE_BYTES} bytes or has a control character`;
    }
    if (!Array.isArray(sticker.emoji) || sticker.emoji.some((emoji) => typeof emoji !== "string" || emoji === "")) {
      return `sticker ${sticker.file} emoji is not a list of emoji`;
    }
    stickers.push({ packId: body.id, file: sticker.file, title: sticker.title, emoji: sticker.emoji as string[] });
  }
  if (body.cover !== undefined && (typeof body.cover !== "string" || !files.has(body.cover))) {
    return "cover is not one of its stickers";
  }
  return {
    id: body.id,
    title,
    author: body.author,
    license: body.license,
    placeholder: body.placeholder === true,
    stickers,
  };
}

const PACK_SOURCES = import.meta.glob<unknown>("../../assets/stickers/*/pack.json", {
  eager: true,
  import: "default",
});
// Each file is its own lazily loaded module, so a pack costs nothing until
// the sticker tab shows it.
const FILE_SOURCES = import.meta.glob<string>("../../assets/stickers/*/*.webp", {
  query: "?inline",
  import: "default",
});

function folderOf(path: string): string {
  const parts = path.split("/");
  return parts[parts.length - 2] ?? "";
}

/** Every bundled pack whose `pack.json` is valid, in folder order. */
export const BUILTIN_STICKER_PACKS: readonly BuiltinStickerPack[] = Object.entries(PACK_SOURCES)
  .sort(([left], [right]) => left.localeCompare(right, "en"))
  .flatMap(([path, value]) => {
    const pack = parseStickerPack(folderOf(path), value);
    return typeof pack === "string" ? [] : [pack];
  });

export function builtinStickerKey(sticker: BuiltinSticker): string {
  return `builtin:${sticker.packId}/${sticker.file}`;
}

/** The bundled sticker's WebP bytes. */
export async function builtinStickerBytes(sticker: BuiltinSticker): Promise<Uint8Array> {
  const load = FILE_SOURCES[`../../assets/stickers/${sticker.packId}/${sticker.file}`];
  if (load === undefined) throw new Error(`missing bundled sticker ${sticker.packId}/${sticker.file}`);
  const url = await load();
  const comma = url.indexOf(",");
  const binary = atob(url.slice(comma + 1));
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}

/**
 * The personal-sticker id a built-in sticker sends as. Its bytes are stored
 * in the current account's sticker folder on every pick (the host writes a
 * file only once per identity), so an account switch never sends an id the
 * new account does not hold.
 */
export async function builtinStickerId(sticker: BuiltinSticker): Promise<string> {
  const stored = await expressionsStoreSticker(await builtinStickerBytes(sticker));
  return stored.stickerId;
}
