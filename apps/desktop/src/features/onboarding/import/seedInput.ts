export const MAX_SEED_INPUT_BYTES = 512;

export interface SeedInputAnalysis {
  normalized: string;
  wordCount: number;
  supportedWordCount: boolean;
  withinByteLimit: boolean;
  canSubmit: boolean;
}

export function analyzeSeedInput(value: string): SeedInputAnalysis {
  const normalized = normalizeSeedInput(value);
  const wordCount =
    normalized.length === 0 ? 0 : normalized.split(" ").length;
  const supportedWordCount = wordCount === 12 || wordCount === 24;
  const withinByteLimit =
    new TextEncoder().encode(normalized).byteLength <= MAX_SEED_INPUT_BYTES;
  return {
    normalized,
    wordCount,
    supportedWordCount,
    withinByteLimit,
    canSubmit:
      normalized.length > 0 && supportedWordCount && withinByteLimit,
  };
}

export function eraseSeedRef(seedRef: { current: string }): void {
  seedRef.current = "";
}

function normalizeSeedInput(value: string): string {
  return value.trim().split(/\s+/).filter(Boolean).join(" ");
}
