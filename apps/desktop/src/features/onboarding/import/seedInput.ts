export const MAX_SEED_INPUT_BYTES = 512;

export interface SeedInputAnalysis {
  normalized: string;
  wordCount: number;
  supportedWordCount: boolean;
  structurallyValid: boolean;
  invalidWordIndexes: number[];
  withinByteLimit: boolean;
  canSubmit: boolean;
}

export function analyzeSeedInput(value: string): SeedInputAnalysis {
  const normalized = normalizeSeedInput(value);
  const words = normalized.length === 0 ? [] : normalized.split(" ");
  const wordCount = words.length;
  const supportedWordCount = wordCount === 12 || wordCount === 24;
  const invalidWordIndexes = words.flatMap((word, index) =>
    /^[a-z]+$/u.test(word) ? [] : [index],
  );
  const structurallyValid = invalidWordIndexes.length === 0;
  const withinByteLimit =
    new TextEncoder().encode(normalized).byteLength <= MAX_SEED_INPUT_BYTES;
  return {
    normalized,
    wordCount,
    supportedWordCount,
    structurallyValid,
    invalidWordIndexes,
    withinByteLimit,
    canSubmit:
      normalized.length > 0 &&
      supportedWordCount &&
      structurallyValid &&
      withinByteLimit,
  };
}

/**
 * The paste parser: spaces, newlines, commas and semicolon lists, numbered lines ("1. word",
 * "2) word") and bullets, in any case. A list marker is dropped; a word keeps only its letters.
 */
export function splitSeedWords(value: string): string[] {
  return foldSeedWord(value.normalize("NFKC"))
    .split(/[\s,;]+/u)
    .map((token) => token
      .replace(/^(?:\d{1,3}[.)\]:-]?|[-*•])+/u, "")
      .replace(/^[^\p{L}]+/u, "")
      .replace(/[^\p{L}]+$/u, ""))
    .filter((token) => token.length > 0 && !/^\d+$/u.test(token));
}

/**
 * Lowercases typed words the way the backend reads them (HUNT-recovery-2): a Turkish keyboard
 * types `İ` for a capital `i`, a Turkish lowercasing turns `I` into `ı`, and an English one turns
 * `İ` into `i` plus a combining dot. Every recovery word is ASCII, so each can only mean `i`.
 */
export function foldSeedWord(value: string): string {
  return value.replace(/[İı]/gu, "i").toLocaleLowerCase("en").replace(/i̇/gu, "i");
}

export function composeSeedWords(words: readonly string[]): string {
  return words.map((word) => word.trim()).filter(Boolean).join(" ");
}

/** The phrase lengths the backend restores (`hub-crypto` `validate_word_count`). */
export const SEED_WORD_COUNTS = [12, 24] as const;

/**
 * G8-01: the composer's fields at `count`, keeping every typed word in its place; null when a
 * shorter form would drop a typed word.
 */
export function resizeSeedWords(words: readonly string[], count: number): string[] | null {
  if (words.slice(count).some((word) => word.length > 0)) return null;
  return [...words.slice(0, count), ...Array.from({ length: Math.max(0, count - words.length) }, () => "")];
}

/**
 * What the import screen flags while words go in (review F03: typing is progress, not a mistake):
 * a word that cannot be a recovery word once its field is left (never the one being typed), and
 * the 12-or-24 rule once Continue is pressed or a phrase is pasted (`countChecked`), or at once
 * when a paste brought more words than the fields hold.
 */
export function seedEntryFeedback(input: {
  words: readonly string[];
  typingIndex: number | null;
  countChecked: boolean;
  overflowWordCount: number;
}): { invalidWordIndexes: number[]; countRule: boolean; wordRule: boolean } {
  const invalidWordIndexes = input.words.flatMap((word, index) =>
    word.length > 0 && index !== input.typingIndex && !/^[a-z]+$/u.test(word) ? [index] : [],
  );
  const typed = input.words.filter((word) => word.trim().length > 0).length;
  return {
    invalidWordIndexes,
    countRule:
      typed > 0 &&
      (input.overflowWordCount > 0 ||
        (input.countChecked && !(SEED_WORD_COUNTS as readonly number[]).includes(typed))),
    wordRule: invalidWordIndexes.length > 0,
  };
}

export function eraseSeedRef(seedRef: { current: string }): void {
  seedRef.current = "";
}

function normalizeSeedInput(value: string): string {
  return value.trim().split(/\s+/).filter(Boolean).join(" ");
}
