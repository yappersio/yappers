// Pinned primary datasets: Emoji 17, CLDR 48.2 Turkish base + derived annotations. No CDN helpers.
import type { CompactEmoji } from "emojibase";
import english from "emojibase-data/en/compact.json";
import groups from "emojibase-data/en/messages.json";
import githubCodes from "emojibase-data/en/shortcodes/github.json";
import emojibaseCodes from "emojibase-data/en/shortcodes/emojibase.json";
import cldrCodes from "emojibase-data/en/shortcodes/cldr.json";
import iamcalCodes from "emojibase-data/en/shortcodes/iamcal.json";
import turkishBase from "cldr-annotations-full/annotations/tr/annotations.json";
import turkishDerived from "cldr-annotations-derived-full/annotationsDerived/tr/annotations.json";

import { fold } from "../../app/notifications/mentions";
import { composerMessages as turkishCopy } from "../../i18n/catalogs/tr/composer";
import qualified from "./data/emojiQualification17.json";
import { EMOJI, type EmojiEntry, type EmojiSkinTone } from "./emojiData";
import { normalizedEmojiHex, normalizedHexcode } from "../../shared/emoji/emojiUnicode";
import type { EmojiCatalog } from "./emojiCatalog";

interface Annotation { default?: string[]; tts?: string[] }
type CodeMap = Readonly<Record<string, string | readonly string[]>>;

function asCodes(value: string | readonly string[] | undefined): readonly string[] {
  return value === undefined ? [] : typeof value === "string" ? [value] : value;
}

function slug(value: string): string {
  return fold(value).replace(/[^\p{L}\p{N}_+-]+/gu, "_").replace(/^_+|_+$/gu, "");
}

export function buildEmojiCatalog(): EmojiCatalog {
  const canonical = qualified.glyphs as Readonly<Record<string, string>>;
  const annotations = new Map<string, Annotation>();
  for (const source of [turkishBase.annotations.annotations, turkishDerived.annotationsDerived.annotations]) {
    for (const [char, annotation] of Object.entries(source)) annotations.set(normalizedEmojiHex(char), annotation);
  }
  const legacy = new Map(EMOJI.map((entry) => [normalizedEmojiHex(entry.char), entry]));
  const tables: CodeMap[] = [githubCodes, emojibaseCodes, cldrCodes, iamcalCodes];
  const all: EmojiEntry[] = [];
  const entries: EmojiEntry[] = [];
  const byChar = new Map<string, EmojiEntry>();
  const byHexcode = new Map<string, EmojiEntry>();
  const byShortcode = new Map<string, EmojiEntry>();

  function add(row: CompactEmoji, baseChar?: string): EmojiEntry | null {
    if (row.group === undefined) return null; // Ungrouped regional-indicator letters are not RGI emoji.
    const key = normalizedHexcode(row.hexcode);
    const char = canonical[key];
    if (char === undefined) throw new Error(`Missing Emoji 17 qualification: ${key}`);
    const annotation = annotations.get(key);
    const tr = annotation?.tts?.[0];
    if (!tr) throw new Error(`Missing CLDR Turkish annotation: ${key}`);
    const previous = legacy.get(key);
    const names = new Set<string>(previous === undefined ? [] : [previous.shortcode, ...previous.aliases]);
    for (const table of tables) for (const name of asCodes(table[row.hexcode] ?? table[key])) names.add(name);
    for (const name of row.shortcodes ?? []) names.add(name);
    names.add(slug(row.label));
    names.add(slug(tr));
    const codes = [...names].filter(Boolean);
    const shortcode = previous?.shortcode ?? asCodes(githubCodes[row.hexcode] ?? githubCodes[key])[0]
      ?? asCodes(emojibaseCodes[row.hexcode] ?? emojibaseCodes[key])[0] ?? slug(row.label);
    const tones = [...char].flatMap((point) => {
      const code = point.codePointAt(0)!;
      return code >= 0x1f3fb && code <= 0x1f3ff ? [(code - 0x1f3fa) as EmojiSkinTone] : [];
    });
    const entry: EmojiEntry = {
      char, en: row.label, tr,
      words: [...(row.tags ?? []), ...(annotation.default ?? []), previous?.words ?? ""].join(" "),
      shortcode, aliases: codes.filter((name) => name !== shortcode),
      hexcode: key, group: row.group, order: row.order ?? 0, baseChar: baseChar ?? char, tones,
    };
    all.push(entry);
    byChar.set(char, entry);
    byChar.set(row.unicode, entry);
    if (previous !== undefined) byChar.set(previous.char, entry);
    byHexcode.set(key, entry);
    if (baseChar === undefined) entries.push(entry);
    const variants = (row.skins ?? []).flatMap((skin) => {
      const added = add({ ...skin, group: skin.group ?? row.group }, baseChar ?? char);
      return added === null ? [] : [added];
    });
    if (variants.length > 0) entry.variants = variants;
    return entry;
  }
  for (const row of english) add(row);
  all.sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
  entries.sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
  for (const entry of all) {
    for (const code of [entry.shortcode, ...entry.aliases]) {
      if (!byShortcode.has(fold(code))) byShortcode.set(fold(code), entry);
    }
  }
  // Historical aliases retain their exact meaning even if a vendor reuses an alias.
  for (const previous of EMOJI) {
    const entry = byHexcode.get(normalizedEmojiHex(previous.char));
    if (!entry) throw new Error(`Missing historical emoji: ${previous.en}`);
    for (const code of [previous.shortcode, ...previous.aliases]) byShortcode.set(fold(code), entry);
  }
  if (all.length !== qualified.fullyQualified + qualified.components || byHexcode.size !== all.length) {
    throw new Error("Incomplete or duplicate Emoji 17 catalog");
  }
  return {
    entries, all,
    categories: groups.groups.map((group) => ({ id: group.order, key: group.key, en: group.message,
      tr: turkishCopy.emojiCategoryLabel(group.key) })),
    byChar, byHexcode, byShortcode, version: "17.0",
    stats: { fullyQualified: qualified.fullyQualified, components: qualified.components, total: all.length,
      maxUtf16: Math.max(...all.map((entry) => entry.char.length)),
      maxUtf8: Math.max(...all.map((entry) => new TextEncoder().encode(entry.char).byteLength)) },
  };
}
