import { fold } from "../../app/notifications/mentions";
import { matchLinkAt } from "../../shared/ui/composite/messageMarkup/linkSyntax";

import { EMOJI, type EmojiEntry } from "./emojiData";
import { getLoadedEmojiCatalog, type EmojiCatalog } from "./emojiCatalog";

export const EMOJI_SUGGESTION_MAX = 8;
const SHORTCODE_MAX = 256;
const TOKEN_CHARACTER = /[\p{L}\p{N}_+-]/u;

export interface EmojiShortcodeToken {
  start: number;
  end: number;
  query: string;
  closed: boolean;
}

/** While writing, an unfinished code run is treated as code too. Escaped ticks stay text. */
function inCodeOrLink(value: string, position: number): boolean {
  let codeRun = 0;
  for (let at = 0; at < position;) {
    const char = value[at];
    if (char === "\\") { at += 2; continue; }
    if (char === "`") {
      let end = at + 1;
      while (value[end] === "`") ++end;
      const size = end - at;
      if (codeRun === 0) codeRun = size;
      else if (size === codeRun) codeRun = 0;
      at = end;
      continue;
    }
    if (codeRun === 0 && (char === "h" || char === "H" || char === "w" || char === "W" || char === "<")) {
      const link = matchLinkAt(value, at);
      if (link !== null) {
        if (position >= link.start && position < link.end) return true;
        at = link.next;
        continue;
      }
    }
    ++at;
  }
  return codeRun !== 0;
}

/** A prefix opens after two letters; exact closed aliases such as :+1: also work. */
export function findEmojiShortcodeToken(value: string, caret: number): EmojiShortcodeToken | null {
  if (caret < 1 || caret > value.length) return null;
  const before = value.slice(Math.max(0, caret - SHORTCODE_MAX - 2), caret);
  const found = /:([\p{L}\p{N}_+-]+)(:?)$/u.exec(before);
  if (found === null) return null;
  const query = found[1]!;
  const closed = found[2] === ":";
  if (query.length > SHORTCODE_MAX || (!closed && !/^\p{L}{2}/u.test(query))) return null;
  const start = caret - found[0].length;
  if (start > 0 && /[\p{L}\p{N}_:\\/]/u.test(value[start - 1]!)) return null;
  if (inCodeOrLink(value, start)) return null;
  let end = caret;
  if (!closed) {
    while (end < value.length && TOKEN_CHARACTER.test(value[end]!)) ++end;
    if (value[end] === ":") ++end;
  }
  return { start, end, query, closed };
}

const exact = new Map<string, EmojiEntry>();
for (const entry of EMOJI) for (const shortcode of [entry.shortcode, ...entry.aliases]) exact.set(shortcode, entry);
function indexEntries(entries: readonly EmojiEntry[]) {
  return entries.map((entry, order) => {
  const shortcodes = [entry.shortcode, ...entry.aliases];
  return { entry, order, shortcodes: shortcodes.map(fold),
    words: fold(`${entry.en} ${entry.tr} ${entry.words}`).split(/\s+/u) };
  });
}
const indexed = indexEntries(EMOJI);
const catalogIndexes = new WeakMap<EmojiCatalog, ReturnType<typeof indexEntries>>();
function fullIndex(catalog: EmojiCatalog | null) {
  if (catalog === null) return indexed;
  let found = catalogIndexes.get(catalog);
  if (found === undefined) { found = indexEntries(catalog.all); catalogIndexes.set(catalog, found); }
  return found;
}

/** A shortcode prefix ranks first, then bilingual names/words; recents lead within each rank. */
export function emojiShortcodeMatches(query: string, recents: readonly string[] = [],
  limit: number = EMOJI_SUGGESTION_MAX, catalog: EmojiCatalog | null = getLoadedEmojiCatalog()): EmojiEntry[] {
  const needle = fold(query);
  if (needle.length < 2) return [];
  const recent = new Map(recents.map((char, index) => [char, index]));
  const ranked = fullIndex(catalog).flatMap((candidate) => {
    if (candidate.entry.group === 2) return []; // Isolated modifiers are choices in tone controls.
    const rank = candidate.shortcodes.some((code) => code.startsWith(needle)) ? 0 :
      candidate.words.some((word) => word.startsWith(needle)) ? 1 : -1;
    return rank === -1 ? [] : [{ ...candidate, rank, recent: recent.get(candidate.entry.char) ?? Infinity }];
  });
  ranked.sort((left, right) => left.rank - right.rank || left.recent - right.recent || left.order - right.order);
  return ranked.slice(0, Math.min(EMOJI_SUGGESTION_MAX, Math.max(0, limit))).map(({ entry }) => entry);
}

/** Show the matching conventional alias when the writer is typing one. */
export function matchingEmojiShortcode(entry: EmojiEntry, query: string): string {
  return [entry.shortcode, ...entry.aliases].find((code) => fold(code).startsWith(fold(query))) ?? entry.shortcode;
}

export function applyEmojiShortcode(value: string, token: EmojiShortcodeToken,
  entry: EmojiEntry): { value: string; caret: number; entry: EmojiEntry } | null {
  if (entry.group === 2) return null;
  return { value: value.slice(0, token.start) + entry.char + value.slice(token.end),
    caret: token.start + entry.char.length, entry };
}

/** A typed closing colon changes only its token; a pending programmatic edit is not typed input. */
export function replaceCompletedEmoji(value: string, caret: number, displayedValue: string = value,
  catalog: EmojiCatalog | null = getLoadedEmojiCatalog()):
  { value: string; caret: number; entry: EmojiEntry } | null {
  if (value !== displayedValue) return null;
  const token = findEmojiShortcodeToken(value, caret);
  if (token === null || !token.closed) return null;
  const entry = catalog === null ? exact.get(token.query.toLowerCase()) : catalog.byShortcode.get(fold(token.query));
  return entry === undefined ? null : applyEmojiShortcode(value, token, entry);
}
