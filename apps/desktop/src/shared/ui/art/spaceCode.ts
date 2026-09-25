// Space codes (design-system 11.3): Relay's doors, Night Transit's badges
// and the portal HUDs show a three-letter code derived from the Space's
// name. Two or more words: the first letters of the first two words plus
// the next consonant of the second; one word: the first letter plus the
// next two consonants (Y is a consonant). Letters only, padded with the next
// letters when short, uppercased in the name's own language (never the UI
// locale, so a code never changes with the UI language). A code taken by
// another Space of the account gets its last letter replaced by a digit 2 to
// 9; `spaceCodes` assigns them in the order of `fnv1a32(spaceId)`, never in
// switcher order, so reordering the switcher never renames a door.

import { userTextLang } from "../../theme/userTextLang";
import { fnv1a32 } from "./seed";

export const SPACE_CODE_LENGTH = 3;

const VOWELS = new Set([..."aeiou\u0131\u00f6\u00fc\u00e2\u00ee\u00fb\u00e0\u00e1\u00e4\u00e5\u00e6\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ef\u00f2\u00f3\u00f4\u00f5\u00f8\u00f9\u00fa\u0153"]);
const LETTER = /\p{L}/u;

function isConsonant(letter: string, lang: string): boolean {
  return !VOWELS.has(letter.toLocaleLowerCase(lang));
}

function words(name: string, lang: string): string[] {
  const segmenter = new Intl.Segmenter(lang, { granularity: "word" });
  const found: string[] = [];
  for (const segment of segmenter.segment(name)) {
    if (!segment.isWordLike) continue;
    const letters = [...segment.segment].filter((char) => LETTER.test(char)).join("");
    if (letters.length > 0) found.push(letters);
  }
  return found;
}

/** Picks `first`, then consonants of `rest`, padding with the next unused letters. */
function codeLetters(first: string[], rest: string[], lang: string): string[] {
  const code = [...first];
  const used = new Set<number>();
  for (let index = 0; index < rest.length && code.length < SPACE_CODE_LENGTH; index += 1) {
    if (isConsonant(rest[index], lang)) {
      code.push(rest[index]);
      used.add(index);
    }
  }
  // Short: the next letters after the last one used, then any left.
  const last = used.size === 0 ? -1 : Math.max(...used);
  for (let index = last + 1; index < rest.length && code.length < SPACE_CODE_LENGTH; index += 1) {
    if (!used.has(index)) {
      code.push(rest[index]);
      used.add(index);
    }
  }
  for (let index = 0; index < rest.length && code.length < SPACE_CODE_LENGTH; index += 1) {
    if (!used.has(index)) code.push(rest[index]);
  }
  return code;
}

/** The code of one name, before collisions. */
export function baseSpaceCode(name: string, lang: string = userTextLang(name)): string {
  const found = words(name, lang);
  if (found.length === 0) return "";
  let letters: string[];
  if (found.length >= 2) {
    const second = [...found[1]];
    letters = codeLetters([[...found[0]][0], second[0]], second.slice(1), lang);
  } else {
    const only = [...found[0]];
    letters = codeLetters([only[0]], only.slice(1), lang);
  }
  // Each letter is uppercased on its own and keeps its first character, so
  // an expanding capital (the German sharp s, a ligature) never lengthens the code.
  return letters
    .slice(0, SPACE_CODE_LENGTH)
    .map((letter) => [...letter.toLocaleUpperCase(lang)][0] ?? letter)
    .join("");
}

/**
 * The code of `name` given the codes already `taken` in the account: its
 * base code, or the base code with its last letter replaced by the first
 * free digit 2 to 9. Callers assigning several Spaces go through
 * `spaceCodes`, which fixes the order.
 */
export function spaceCode(name: string, lang: string, taken: ReadonlySet<string>): string {
  const base = baseSpaceCode(name, lang);
  if (base === "" || !taken.has(base)) return base;
  const stem = [...base].slice(0, -1).join("");
  for (let digit = 2; digit <= 9; digit += 1) {
    const candidate = `${stem}${digit}`;
    if (!taken.has(candidate)) return candidate;
  }
  return base;
}

/** The codes of every Space of the account, collisions resolved in `fnv1a32(spaceId)` order. */
export function spaceCodes(spaces: ReadonlyArray<{ id: string; name: string }>): Map<string, string> {
  const ordered = [...spaces].sort((a, b) => fnv1a32(a.id) - fnv1a32(b.id) || (a.id < b.id ? -1 : 1));
  const taken = new Set<string>();
  const codes = new Map<string, string>();
  for (const space of ordered) {
    const code = spaceCode(space.name, userTextLang(space.name), taken);
    taken.add(code);
    codes.set(space.id, code);
  }
  return codes;
}
