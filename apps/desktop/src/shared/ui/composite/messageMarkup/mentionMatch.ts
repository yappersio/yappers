// Mentions in message text (test round 1, T22): "@" and a member's name, written the way
// `app/notifications/mentions.ts` reads them, so the pill a reader sees and the notification a
// mention causes agree. A name matches whole, in either case and ignoring accents (a typed
// "@cagri" is a name written with a cedilla and a breve; the Turkish dotless i counts as an i),
// at word boundaries: "mail@caner.test" holds "@caner" but is an address, and "@Canerlar" names
// someone else. A suffix after an apostrophe ("@Caner'e") leaves the name whole. The longest name
// that fits wins, so "@Deniz Aydin" is one mention when both "Deniz" and "Deniz Aydin" are names.
// Unlike the notification's yes-or-no check, this reports where each mention is in the text.

const MARKS = /\p{M}/gu;
const DOTLESS_I = /\u{131}/gu;
const WORD_BEFORE = /^[\p{L}\p{N}_.]$/u;
const WORD_AFTER = /^[\p{L}\p{N}_]/u;
const WHITESPACE = /^\s$/u;
/** A name shorter than this cannot be a mention: "@a" is too often something else. */
const MIN_NAME_LENGTH = 2;
/** Names are read up to this long; a longer name cannot be a mention. */
const MAX_NAME_LENGTH = 64;
/** A text is read for this many "@" at most. */
const MAX_AT_SIGNS = 64;

/** One character in the form names are compared in. */
function foldCharacter(character: string): string {
  return character.normalize("NFD").replace(MARKS, "").replace(DOTLESS_I, "i").toLowerCase();
}

/** A name in the compared form: folded, its white space runs one space, its ends trimmed. */
function foldName(name: string): string {
  let folded = "";
  for (const character of name) {
    if (WHITESPACE.test(character)) {
      if (folded !== "" && !folded.endsWith(" ")) folded += " ";
    } else {
      folded += foldCharacter(character);
    }
  }
  return folded.trimEnd();
}

interface DirectoryName {
  folded: string;
  self: boolean;
}

/** The names a "@" may stand for, by their first character (built by `buildMentionDirectory`). */
export interface MentionDirectory {
  readonly byFirst: ReadonlyMap<string, readonly DirectoryName[]>;
  /** The length of the longest name. */
  readonly longest: number;
}

/**
 * The directory of `names` (a Space's members, or the two people of a conversation);
 * `selfNames` are the reader's own, whose mentions show as the reader's. Names too short or too
 * long, and repeats, are left out.
 */
export function buildMentionDirectory(
  names: readonly string[],
  selfNames: readonly string[],
): MentionDirectory {
  const own = new Set(selfNames.map(foldName));
  const seen = new Set<string>();
  const byFirst = new Map<string, DirectoryName[]>();
  let longest = 0;
  for (const name of [...names, ...selfNames]) {
    const folded = foldName(name);
    const outOfRange = folded.length < MIN_NAME_LENGTH || folded.length > MAX_NAME_LENGTH;
    if (outOfRange || seen.has(folded)) continue;
    seen.add(folded);
    longest = Math.max(longest, folded.length);
    const list = byFirst.get(folded[0]!) ?? [];
    list.push({ folded, self: own.has(folded) });
    byFirst.set(folded[0]!, list);
  }
  for (const list of byFirst.values()) {
    list.sort((left, right) => right.folded.length - left.folded.length);
  }
  return { byFirst, longest };
}

/** A directory that recognises nobody. */
export const EMPTY_MENTION_DIRECTORY: MentionDirectory = { byFirst: new Map(), longest: 0 };

/** One mention: `text.slice(start, end)` includes the "@". */
export interface MentionSpan {
  start: number;
  end: number;
  /** The name is the reader's own. */
  self: boolean;
}

/** The character that ends at `index`, or "". */
function before(text: string, index: number): string {
  if (index <= 0) return "";
  const unit = text.charCodeAt(index - 1);
  if (unit >= 0xdc00 && unit <= 0xdfff && index > 1) return text.slice(index - 2, index);
  return text[index - 1]!;
}

/** The folded form of the text after an "@", and where each folded unit ends in the text. */
function foldedTail(text: string, from: number, limit: number): { folded: string; ends: number[] } {
  let folded = "";
  const ends: number[] = [];
  let index = from;
  while (index < text.length && folded.length < limit) {
    const point = text.codePointAt(index)!;
    const character = String.fromCodePoint(point);
    index += character.length;
    if (WHITESPACE.test(character)) {
      // A "@" followed by a space names nobody.
      if (folded === "") break;
      if (folded.endsWith(" ")) {
        ends[ends.length - 1] = index;
        continue;
      }
      folded += " ";
      ends.push(index);
      continue;
    }
    const form = foldCharacter(character);
    for (let unit = 0; unit < form.length; unit += 1) {
      folded += form[unit]!;
      ends.push(index);
    }
  }
  return { folded, ends };
}

/** The mentions in `text`, in order. */
export function findMentions(text: string, directory: MentionDirectory): MentionSpan[] {
  const spans: MentionSpan[] = [];
  if (directory.longest === 0) return spans;
  let searchFrom = 0;
  for (let seen = 0; seen < MAX_AT_SIGNS; seen += 1) {
    const at = text.indexOf("@", searchFrom);
    if (at < 0) break;
    searchFrom = at + 1;
    if (WORD_BEFORE.test(before(text, at))) continue;
    const { folded, ends } = foldedTail(text, at + 1, directory.longest + 1);
    const candidates = directory.byFirst.get(folded[0] ?? "");
    if (candidates === undefined) continue;
    for (const candidate of candidates) {
      if (!folded.startsWith(candidate.folded)) continue;
      const next = folded[candidate.folded.length];
      if (next !== undefined && WORD_AFTER.test(next)) continue;
      const end = ends[candidate.folded.length - 1]!;
      spans.push({ start: at, end, self: candidate.self });
      searchFrom = end;
      break;
    }
  }
  return spans;
}
