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

export function splitSeedWords(value: string): string[] {
  const normalized = normalizeSeedInput(value).toLocaleLowerCase("en");
  return normalized.length === 0 ? [] : normalized.split(" ");
}

export function composeSeedWords(words: readonly string[]): string {
  return words.map((word) => word.trim()).filter(Boolean).join(" ");
}

export function eraseSeedRef(seedRef: { current: string }): void {
  seedRef.current = "";
}

function normalizeSeedInput(value: string): string {
  return value.trim().split(/\s+/).filter(Boolean).join(" ");
}
