export const MAX_PROFILE_STATUS_GRAPHEMES = 15;
/** The backend's display name limit, in UTF-8 bytes of the trimmed name. */
export const MAX_DISPLAY_NAME_BYTES = 128;
/** The backend's limit for About (and Status), in UTF-8 bytes of the trimmed text. */
export const MAX_PROFILE_TEXT_BYTES = 4096;

export interface ProfileDraftAnalysis {
  displayName: string;
  about: string;
  status: string;
  statusGraphemes: number;
  /** The normalized name's UTF-8 length, what {@link MAX_DISPLAY_NAME_BYTES} bounds. */
  displayNameBytes: number;
  /** The normalized About's UTF-8 length, what {@link MAX_PROFILE_TEXT_BYTES} bounds. */
  aboutBytes: number;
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
  const displayNameBytes = utf8Length(normalizedDisplayName);
  const aboutBytes = utf8Length(normalizedAbout);
  let errorCode: string | null = null;
  if (normalizedDisplayName.length === 0) {
    errorCode = "invalid_display_name";
  } else if (displayNameBytes > MAX_DISPLAY_NAME_BYTES) {
    errorCode = "display_name_too_long";
  } else if (aboutBytes > MAX_PROFILE_TEXT_BYTES) {
    errorCode = "profile_text_too_long";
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
    displayNameBytes,
    aboutBytes,
    errorCode,
    canSubmit: errorCode === null,
  };
}

function normalizeWhitespace(value: string): string {
  return value.trim().replace(/\s+/gu, " ");
}

const UTF8 = new TextEncoder();

function utf8Length(value: string): number {
  return UTF8.encode(value).length;
}

function countGraphemes(value: string): number {
  if (value.length === 0) {
    return 0;
  }
  return Array.from(
    new Intl.Segmenter("en", { granularity: "grapheme" }).segment(value),
  ).length;
}
