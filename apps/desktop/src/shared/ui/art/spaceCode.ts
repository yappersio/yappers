// Space codes (design-system 11.3): Relay's doors, Night Transit's badges
// and the portal HUDs show a short code derived from the Space's name
// (three characters, or two for Night's badges). Two or more words: the
// first letters of the first two words plus the next consonant of the
// second; one word: the first letter plus the next consonants (Y is a
// consonant). Letters only, padded with the next letters when short,
// uppercased in the name's own language (never the UI locale, so a code
// never changes with the UI language). A name without letters takes its
// digits, else letters derived from the Space's id.
//
// A code taken by another Space of the account is resolved with the name's
// own number first (its last run of digits, at most length - 1 of them,
// replacing as many trailing characters: "Crowd Space 12" -> C12, "Team 7" ->
// TM7), then a digit 2 to 9 replacing the last character, then two digits 10
// to 99 replacing the last two, then letters derived from the id; every
// candidate keeps at least one character of the base, so short bases stay
// unique ("X" -> X2, "GO" -> GO2 ... G10).
//
// Codes never change for existing Spaces: `spaceCodes` remembers each
// Space's code device-locally (`hub.space-codes.v1`, the pattern of
// `hub.space-art.v1`) with the name it was made from, keeps a remembered code
// while the name is unchanged, and gives only new or renamed Spaces the first
// free candidate, in the order of `fnv1a32(spaceId)` (never switcher order).

import { userTextLocale } from "../../theme/userTextLang";
import { fnv1a32, mulberry32 } from "./seed";
import { accountStorage } from "../../storage/scopedStorage";

export const SPACE_CODE_LENGTH = 3;

export type SpaceCodeLength = 2 | 3;

const VOWELS = new Set([..."aeiou\u0131\u00f6\u00fc\u00e2\u00ee\u00fb\u00e0\u00e1\u00e4\u00e5\u00e6\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ef\u00f2\u00f3\u00f4\u00f5\u00f8\u00f9\u00fa\u0153"]);
const LETTER = /\p{L}/u;
const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS = "0123456789";
/** How many id-derived candidates are tried before giving up (an account never gets near this). */
const ID_CANDIDATES = 4_096;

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

/** Picks `first`, then consonants of `rest`, padding with the next unused letters, up to `length`. */
function codeLetters(first: string[], rest: string[], lang: string, length: number): string[] {
  const code = [...first];
  const used = new Set<number>();
  for (let index = 0; index < rest.length && code.length < length; index += 1) {
    if (isConsonant(rest[index], lang)) {
      code.push(rest[index]);
      used.add(index);
    }
  }
  // Short: the next letters after the last one used, then any left.
  const last = used.size === 0 ? -1 : Math.max(...used);
  for (let index = last + 1; index < rest.length && code.length < length; index += 1) {
    if (!used.has(index)) {
      code.push(rest[index]);
      used.add(index);
    }
  }
  for (let index = 0; index < rest.length && code.length < length; index += 1) {
    if (!used.has(index)) code.push(rest[index]);
  }
  return code;
}

/** The code of one name before collisions; "" when the name has no letters. */
export function baseSpaceCode(
  name: string,
  lang: string = userTextLocale(name),
  length: SpaceCodeLength = SPACE_CODE_LENGTH,
): string {
  const found = words(name, lang);
  if (found.length === 0) return "";
  let letters: string[];
  if (found.length >= 2) {
    const second = [...found[1]];
    letters = codeLetters([[...found[0]][0], second[0]].slice(0, length), second.slice(1), lang, length);
  } else {
    const only = [...found[0]];
    letters = codeLetters([only[0]], only.slice(1), lang, length);
  }
  // Each letter is uppercased on its own and keeps its first character, so
  // an expanding capital (the German sharp s, a ligature) never lengthens the code.
  return letters
    .slice(0, length)
    .map((letter) => [...letter.toLocaleUpperCase(lang)][0] ?? letter)
    .join("");
}

/** The name's own number: its last run of decimal digits, at most the last `max`; "" when it has none. */
export function nameNumber(name: string, max = SPACE_CODE_LENGTH - 1): string {
  const runs = name.match(/[0-9]+/g);
  if (runs === null) return "";
  return runs[runs.length - 1].slice(-max);
}

/** Letters derived from the Space's id (names without letters or digits, and the last resort). */
function idCode(id: string, length: number, attempt: number): string {
  const random = mulberry32(fnv1a32(`${id}:code:${attempt}`));
  let code = ALPHABET[Math.floor(random() * ALPHABET.length)];
  const pool = attempt === 0 ? ALPHABET : ALPHABET + DIGITS;
  while (code.length < length) code += pool[Math.floor(random() * pool.length)];
  return code;
}

/** The base of a name that has no letters: its first digits, else letters from the id. */
function fallbackBase(name: string, id: string, length: number): string {
  const digits = name.replace(/[^0-9]/g, "").slice(0, length);
  return digits !== "" ? digits : idCode(id, length, 0);
}

/** `digits` in place of the base's last characters, keeping at least one character of the base. */
function withDigits(base: string, digits: string, length: number): string | null {
  const chars = [...base];
  const keep = Math.min(chars.length, length - digits.length);
  if (keep < 1) return null;
  return `${chars.slice(0, keep).join("")}${digits}`;
}

export interface SpaceCodeOptions {
  /** The Space's id: names without letters, and the last resort, derive letters from it. */
  id?: string;
  length?: SpaceCodeLength;
}

/**
 * The code of `name` given the codes already `taken` in the account: its
 * base code, or the first free candidate of the collision order above.
 * Never "". Callers assigning several Spaces go through `spaceCodes`.
 */
export function spaceCode(name: string, lang: string, taken: ReadonlySet<string>, options: SpaceCodeOptions = {}): string {
  const length = options.length ?? SPACE_CODE_LENGTH;
  const id = options.id ?? name;
  const letters = baseSpaceCode(name, lang, length);
  const base = letters === "" ? fallbackBase(name, id, length) : letters;
  if (!taken.has(base)) return base;
  const candidates: string[] = [];
  const own = nameNumber(name, length - 1);
  if (own !== "") candidates.push(own);
  for (let digit = 2; digit <= 9; digit += 1) candidates.push(String(digit));
  if (length >= 3) for (let number = 10; number <= 99; number += 1) candidates.push(String(number));
  for (const digits of candidates) {
    const candidate = withDigits(base, digits, length);
    if (candidate !== null && !taken.has(candidate)) return candidate;
  }
  for (let attempt = 1; attempt <= ID_CANDIDATES; attempt += 1) {
    const candidate = idCode(id, length, attempt);
    if (!taken.has(candidate)) return candidate;
  }
  return base;
}

// ---------------------------------------------------------------------------
// Device-local memory, so codes never change for existing Spaces.

export const SPACE_CODE_STORAGE_KEY = "hub.space-codes.v1";
/** At most this many remembered codes per length (the Space art map's cap). */
export const SPACE_CODE_MAX_ENTRIES = 512;

/** One remembered code: the name it was made from, and the code. */
export type RememberedCode = readonly [name: string, code: string];

export interface SpaceCodeMemory {
  read(length: SpaceCodeLength): ReadonlyMap<string, RememberedCode>;
  write(length: SpaceCodeLength, codes: ReadonlyMap<string, RememberedCode>): void;
}

type StoredCodes = Record<string, Record<string, RememberedCode>>;

function parseMemory(serialized: string | null): StoredCodes {
  if (serialized === null) return {};
  let input: unknown;
  try {
    input = JSON.parse(serialized);
  } catch {
    return {};
  }
  if (typeof input !== "object" || input === null || Array.isArray(input)) return {};
  const out: StoredCodes = {};
  for (const [length, entries] of Object.entries(input as Record<string, unknown>)) {
    if (typeof entries !== "object" || entries === null || Array.isArray(entries)) continue;
    const valid: Record<string, RememberedCode> = {};
    for (const [id, entry] of Object.entries(entries as Record<string, unknown>)) {
      if (Array.isArray(entry) && entry.length === 2 && typeof entry[0] === "string" && typeof entry[1] === "string") {
        valid[id] = [entry[0], entry[1]];
      }
    }
    out[length] = valid;
  }
  return out;
}

/** A memory over a `Storage` (the open account's storage), read once and cached. */
export function createSpaceCodeMemory(getStorage: () => Storage | null): SpaceCodeMemory {
  let cache: StoredCodes | null = null;
  const load = (): StoredCodes => {
    if (cache !== null) return cache;
    let serialized: string | null = null;
    try {
      serialized = getStorage()?.getItem(SPACE_CODE_STORAGE_KEY) ?? null;
    } catch {
      serialized = null;
    }
    cache = parseMemory(serialized);
    return cache;
  };
  return {
    read(length) {
      return new Map(Object.entries(load()[String(length)] ?? {}));
    },
    write(length, codes) {
      const all = load();
      all[String(length)] = Object.fromEntries([...codes].slice(-SPACE_CODE_MAX_ENTRIES));
      try {
        getStorage()?.setItem(SPACE_CODE_STORAGE_KEY, JSON.stringify(all));
      } catch {
        // Storage full or blocked: the codes still hold for this session.
      }
    },
  };
}

export const accountSpaceCodeMemory: SpaceCodeMemory = createSpaceCodeMemory(() => accountStorage);

export interface SpaceCodesOptions {
  length?: SpaceCodeLength;
  /** Where assigned codes are remembered; `null` computes without memory (tests, galleries). */
  memory?: SpaceCodeMemory | null;
}

/**
 * The codes of every Space of the account, by Space id. A remembered code
 * stays while its Space keeps the name it was made from; new and renamed
 * Spaces get the first free candidate, in `fnv1a32(spaceId)` order.
 */
export function spaceCodes(
  spaces: ReadonlyArray<{ id: string; name: string }>,
  options: SpaceCodesOptions = {},
): Map<string, string> {
  const length = options.length ?? SPACE_CODE_LENGTH;
  const memory = options.memory === undefined ? accountSpaceCodeMemory : options.memory;
  const remembered = memory?.read(length) ?? new Map<string, RememberedCode>();
  const codes = new Map<string, string>();
  const taken = new Set<string>();
  const fresh: Array<{ id: string; name: string }> = [];
  for (const space of spaces) {
    const entry = remembered.get(space.id);
    if (entry !== undefined && entry[0] === space.name && !taken.has(entry[1])) {
      codes.set(space.id, entry[1]);
      taken.add(entry[1]);
    } else {
      fresh.push(space);
    }
  }
  fresh.sort((a, b) => fnv1a32(a.id) - fnv1a32(b.id) || (a.id < b.id ? -1 : 1));
  for (const space of fresh) {
    const code = spaceCode(space.name, userTextLocale(space.name), taken, { id: space.id, length });
    taken.add(code);
    codes.set(space.id, code);
  }
  if (memory !== null && fresh.length > 0) {
    const next = new Map(remembered);
    for (const space of fresh) {
      next.delete(space.id);
      next.set(space.id, [space.name, codes.get(space.id) ?? ""]);
    }
    memory.write(length, next);
  }
  return new Map(spaces.map((space) => [space.id, codes.get(space.id) ?? ""]));
}
