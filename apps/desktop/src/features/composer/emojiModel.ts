// The emoji picker's model (test round 1, B4): searching the set by English or Turkish name, the
// recently used emoji, and moving through the grid with the arrow keys. Pure, except the two small
// functions that read and write the recents in the device's storage.

import { fold } from "../../app/notifications/mentions";

import { EMOJI, type EmojiEntry, type EmojiTone } from "./emojiData";
import { getLoadedEmojiCatalog, normalizedEmojiHex, type EmojiCatalog } from "./emojiCatalog";

/** Emoji per row of the grid. */
export const EMOJI_COLUMNS = 8;

/** How many recent emoji the picker keeps: three rows. */
export const EMOJI_RECENT_MAX = 3 * EMOJI_COLUMNS;

/** The name an emoji goes by in the reader's language. */
export function emojiName(entry: EmojiEntry, locale: "en" | "tr"): string {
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

/** The key the recents are kept under on this device. */
export const EMOJI_RECENT_KEY = "hub.emoji.recent.v1";

/** What of the storage the recents use, so a test passes its own. */
export type RecentStorage = Pick<Storage, "getItem" | "setItem">;

/** The recents kept on this device; none where the storage is missing, blocked or holds anything else. */
export function readRecentEmoji(storage: RecentStorage | null = deviceStorage()): string[] {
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

/** Keeps the recents on this device; a storage that refuses is no error (the recents just are not kept). */
export function writeRecentEmoji(recents: readonly string[], storage: RecentStorage | null = deviceStorage()): void {
  try {
    storage?.setItem(EMOJI_RECENT_KEY, JSON.stringify(recents.slice(0, EMOJI_RECENT_MAX)));
  } catch {
    // Private windows and blocked site data: the picker works without its memory.
  }
}

function deviceStorage(): RecentStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** A cell of the grid: which section (the recents, the set) and where in it. */
export interface EmojiCell {
  section: number;
  index: number;
}

export type EmojiMove = { kind: "cell"; cell: EmojiCell } | { kind: "search" };

/** The last section before `before` that holds a cell, or -1. */
function lastFilledSection(sizes: readonly number[], before: number): number {
  for (let at = Math.min(before, sizes.length) - 1; at >= 0; at -= 1) {
    if ((sizes[at] ?? 0) > 0) return at;
  }
  return -1;
}

/**
 * Where an arrow key, Home or End takes the focus from `from`, over sections laid out in rows of
 * `columns` (`sizes[i]` is how many cells section `i` holds, some may hold none). Left and Right go
 * cell by cell across a section's end into the next; Up and Down keep the column, going into the
 * neighbouring section at its near row, and a shorter row takes its last cell; Up from the first
 * row of the first section goes back to the search field. Null for a key that moves nothing.
 */
export function moveEmojiFocus(
  sizes: readonly number[],
  columns: number,
  from: EmojiCell,
  key: string,
): EmojiMove | null {
  const cell = (section: number, index: number): EmojiMove => ({ kind: "cell", cell: { section, index } });
  const size = sizes[from.section] ?? 0;
  const nextSection = (after: number) => sizes.findIndex((count, at) => at > after && count > 0);
  const previousSection = (before: number) => lastFilledSection(sizes, before);
  const column = from.index % columns;
  switch (key) {
    case "ArrowRight": {
      if (from.index + 1 < size) return cell(from.section, from.index + 1);
      const next = nextSection(from.section);
      return next === -1 ? null : cell(next, 0);
    }
    case "ArrowLeft": {
      if (from.index > 0) return cell(from.section, from.index - 1);
      const previous = previousSection(from.section);
      return previous === -1 ? null : cell(previous, (sizes[previous] ?? 1) - 1);
    }
    case "ArrowDown": {
      if (from.index + columns < size) return cell(from.section, from.index + columns);
      // A shorter row below takes the last cell; from the last row the next section's first row.
      if (from.index < Math.floor((size - 1) / columns) * columns) return cell(from.section, size - 1);
      const next = nextSection(from.section);
      return next === -1 ? null : cell(next, Math.min(column, (sizes[next] ?? 1) - 1));
    }
    case "ArrowUp": {
      if (from.index - columns >= 0) return cell(from.section, from.index - columns);
      const previous = previousSection(from.section);
      if (previous === -1) return { kind: "search" };
      const count = sizes[previous] ?? 1;
      const lastRowStart = Math.floor((count - 1) / columns) * columns;
      return cell(previous, Math.min(lastRowStart + column, count - 1));
    }
    case "Home": {
      const first = sizes.findIndex((count) => count > 0);
      return first === -1 ? null : cell(first, 0);
    }
    case "End": {
      const last = lastFilledSection(sizes, sizes.length);
      return last === -1 ? null : cell(last, (sizes[last] ?? 1) - 1);
    }
    default:
      return null;
  }
}
