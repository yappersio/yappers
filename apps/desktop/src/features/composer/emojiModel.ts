// The emoji picker's model (test round 1, B4): searching the set by English or Turkish name, the
// recently used emoji, and moving through the grid with the arrow keys. Pure, except the two small
// functions that read and write the recents in the device's storage.

import { fold } from "../../app/notifications/mentions";

import { EMOJI, type EmojiEntry, type EmojiTone } from "./emojiData";
import { getLoadedEmojiCatalog, normalizedEmojiHex, type EmojiCatalog } from "./emojiCatalog";
import { accountStorage } from "../../shared/storage/scopedStorage";
import type { Locale } from "../../i18n/locale";

/** Emoji per row of the grid. */
export const EMOJI_COLUMNS = 8;

/** How many recent emoji the picker keeps: three rows. */
export const EMOJI_RECENT_MAX = 3 * EMOJI_COLUMNS;

/** The name an emoji goes by in the reader's language; the shipped set names English and Turkish, so other languages read English until their lane adds names. */
export function emojiName(entry: EmojiEntry, locale: Locale): string {
  return locale === "tr" ? entry.tr : entry.en;
}

interface IndexedEmoji {
  entry: EmojiEntry;
  /** Both names, folded. */
  names: readonly string[];
  /** Every word a search may match, folded: both names and the extra words. */
  words: readonly string[];
}

let index: readonly IndexedEmoji[] | null = null;
const catalogIndexes = new WeakMap<EmojiCatalog, readonly IndexedEmoji[]>();

function makeIndex(entries: readonly EmojiEntry[]): readonly IndexedEmoji[] {
  return entries.map((entry) => {
    const names = [fold(entry.en), fold(entry.tr)];
    const aliases = [entry.shortcode, ...entry.aliases].map(fold);
    return { entry, names: [...names, ...aliases],
      words: [...fold(`${entry.en} ${entry.tr} ${entry.words}`).split(/\s+/u), ...aliases,
        ...aliases.flatMap((alias) => alias.split(/[_:-]/u))] };
  });
}

function indexed(catalog: EmojiCatalog | null): readonly IndexedEmoji[] {
  if (catalog === null) return index ??= makeIndex(EMOJI);
  let found = catalogIndexes.get(catalog);
  if (found === undefined) { found = makeIndex(catalog.all); catalogIndexes.set(catalog, found); }
  return found;
}

/**
 * The emoji a search finds, best first. Every word of the query must begin some word of an emoji's
 * English or Turkish name or of its extra words, so "kalp" and "heart" both find the hearts and
 * "grin fa" finds the grinning faces. Case, accents and the Turkish dotless i are folded. An emoji
 * named exactly as the query comes first, then those one of whose names begins with it, then the
 * others; each group keeps the set's order. An empty query finds the whole set.
 */
export function searchEmoji(query: string, catalog: EmojiCatalog | null = getLoadedEmojiCatalog()): EmojiEntry[] {
  const needle = fold(query);
  if (needle === "") return (catalog?.entries ?? EMOJI).slice();
  const wanted = needle.split(" ");
  const exact: EmojiEntry[] = [];
  const beginning: EmojiEntry[] = [];
  const rest: EmojiEntry[] = [];
  for (const candidate of indexed(catalog)) {
    if (!wanted.every((word) => candidate.words.some((known) => known.startsWith(word)))) continue;
    if (candidate.names.includes(needle)) exact.push(candidate.entry);
    else if (candidate.names.some((name) => name.startsWith(needle))) beginning.push(candidate.entry);
    else rest.push(candidate.entry);
  }
  return [...exact, ...beginning, ...rest];
}

/** `recents` with `emoji` first (moved up if it was there), at most `max` long. */
export function pushRecentEmoji(recents: readonly string[], emoji: string, max: number = EMOJI_RECENT_MAX): string[] {
  return [emoji, ...recents.filter((known) => known !== emoji)].slice(0, max);
}

/** The recent emoji that are in the set, in order (an emoji a later version dropped is left out). */
export function recentEmojiEntries(recents: readonly string[], catalog: EmojiCatalog | null = getLoadedEmojiCatalog()): EmojiEntry[] {
  const known = new Map(EMOJI.map((entry) => [entry.char, entry]));
  return recents.flatMap((char) => {
    const entry = catalog === null ? known.get(char) :
      catalog.byChar.get(char) ?? catalog.byHexcode.get(normalizedEmojiHex(char));
    return entry === undefined ? [] : [entry];
  });
}

/** The base plus every maintained variant, including asymmetric multi-person tone combinations. */
export function getEmojiVariants(entry: EmojiEntry, catalog: EmojiCatalog | null = getLoadedEmojiCatalog()): readonly EmojiEntry[] {
  const base = catalog?.byChar.get(entry.baseChar ?? entry.char) ?? entry;
  return [base, ...(base.variants ?? [])];
}

/** A named/searched/recent variant is explicit; a session tone only substitutes an untoned base. */
export function selectEmojiTone(entry: EmojiEntry, tone: EmojiTone,
  catalog: EmojiCatalog | null = getLoadedEmojiCatalog()): EmojiEntry {
  if (tone === 0 || (entry.tones?.length ?? 0) > 0) return entry;
  return getEmojiVariants(entry, catalog).find((variant) => (variant.tones?.length ?? 0) > 0 &&
    variant.tones!.every((known) => known === tone)) ?? entry;
}

/** The popular set the Recent tab starts from and tops up with, in this order. */
export const DEFAULT_EMOJI_RECENTS: readonly string[] = ["👍", "❤️", "😂", "😮", "😢", "🙏", "🔥", "🎉", "👀", "😊"];

/** The Recent tab never reads empty: what was used comes first, then the defaults not already in it. */
export function withDefaultRecents(recents: readonly string[], target: number = DEFAULT_EMOJI_RECENTS.length): string[] {
  if (recents.length >= target) return [...recents];
  const filled = [...recents];
  for (const emoji of DEFAULT_EMOJI_RECENTS) {
    if (filled.length >= target) break;
    if (!filled.includes(emoji)) filled.push(emoji);
  }
  return filled;
}

/** The key the recents are kept under on this device. */
export const EMOJI_RECENT_KEY = "hub.emoji.recent.v1";

/** What of the storage the recents use, so a test passes its own. */
export type RecentStorage = Pick<Storage, "getItem" | "setItem">;

/** The recents kept on this device; none where the storage is missing, blocked or holds anything else. */
export function readRecentEmoji(storage: RecentStorage | null = accountStorage): string[] {
  try {
    const raw = storage?.getItem(EMOJI_RECENT_KEY) ?? null;
    if (raw === null) return [];
    const value: unknown = JSON.parse(raw);
    if (!Array.isArray(value)) return [];
    const chars = value.filter(
      (item): item is string => typeof item === "string" && item.length > 0 && item.length <= 16,
    );
    return chars.slice(0, EMOJI_RECENT_MAX);
  } catch {
    return [];
  }
}

/**
 * Records one use of `emoji`: read fresh, moved to the front, written back, so a picker open
 * somewhere else never overwrites it with an older copy.
 */
export function recordRecentEmoji(emoji: string, storage: RecentStorage | null = accountStorage): void {
  writeRecentEmoji(pushRecentEmoji(readRecentEmoji(storage), emoji), storage);
}

/** Keeps the recents on this device; a storage that refuses is no error (the recents just are not kept). */
export function writeRecentEmoji(recents: readonly string[], storage: RecentStorage | null = accountStorage): void {
  try {
    storage?.setItem(EMOJI_RECENT_KEY, JSON.stringify(recents.slice(0, EMOJI_RECENT_MAX)));
  } catch {
    // Private windows and blocked site data: the picker works without its memory.
  }
}
