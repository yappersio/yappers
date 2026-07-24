export const MAX_PROFILE_STATUS_GRAPHEMES = 15;

export interface ProfileDraftAnalysis {
  displayName: string;
  about: string;
  status: string;
  statusGraphemes: number;
  errorCode: string | null;
  canSubmit: boolean;
}

export function analyzeProfileDraft(
  displayName: string,
  about: string,
  status: string,
): ProfileDraftAnalysis {
  const statusHasControlCharacter = /[\u0000-\u001f\u007f]/u.test(status);
  const normalizedDisplayName = normalizeWhitespace(displayName);
  const normalizedAbout = about.trim();
  const normalizedStatus = normalizeWhitespace(status);
  const statusGraphemes = countGraphemes(normalizedStatus);
  let errorCode: string | null = null;
  if (normalizedDisplayName.length === 0) {
    errorCode = "invalid_display_name";
  } else if (statusHasControlCharacter) {
    errorCode = "invalid_profile_status";
  } else if (statusGraphemes > MAX_PROFILE_STATUS_GRAPHEMES) {
    errorCode = "profile_status_too_long";
  }

  return {
    displayName: normalizedDisplayName,
    about: normalizedAbout,
    status: normalizedStatus,
    statusGraphemes,
    errorCode,
    canSubmit: errorCode === null,
  };
}

function normalizeWhitespace(value: string): string {
  return value.trim().replace(/\s+/gu, " ");
}

function countGraphemes(value: string): number {
  if (value.length === 0) {
    return 0;
  }
  return Array.from(
    new Intl.Segmenter("en", { granularity: "grapheme" }).segment(value),
  ).length;
}
