// Short codes as people type them (plan slice FF1). A personal friend code
// is 10 characters shown `XXXXX-XXXXX`, a Space code 8 shown `XXXX-XXXX`,
// both in Crockford base32 (0-9 and A-Z without I, L, O, U). The backend
// reads input forgivingly (uppercase, dashes and spaces dropped, I and L as
// 1, O as 0); these helpers do the same for what the field shows while the
// person types, and tell a code from a long invite (`hubfriend2:`,
// `hubinvite1:`, `hubjoin1:`), which always carries a colon and is left
// exactly as pasted. Besides the plain dash and space they take the ones a
// paste brings (en and em dashes, the non-breaking hyphen, the no-break
// space), which the backend itself would refuse: a code always goes out in
// its displayed form.

/** Which code a field expects: its grouping while typing (5 + 5, or 4 + 4). */
export type ShortCodeKind = "friend" | "space";

export const SHORT_CODE_LENGTH: Record<ShortCodeKind, number> = { friend: 10, space: 8 };

/**
 * What may stand between a code's groups, as the inside of a character
 * class: any space, the dash (hyphen-minus), the Unicode hyphens and dashes
 * (U+2010 to U+2015) and the minus sign (U+2212).
 */
const SEPARATOR_CLASS = "\\s\\-\\u2010-\\u2015\\u2212";

/** Text that can only be a code: letters, digits, dashes and spaces. */
const CODE_TEXT = new RegExp(`^[0-9A-Za-z${SEPARATOR_CLASS}]*$`, "u");
const SEPARATORS = new RegExp(`[${SEPARATOR_CLASS}]`, "gu");
const ENDS_IN_SEPARATOR = new RegExp(`[${SEPARATOR_CLASS}]$`, "u");
const SEPARATOR = new RegExp(`[${SEPARATOR_CLASS}]`, "u");

/** The code's characters as the backend reads them. */
function codeCharacters(text: string): string {
  return text
    .toUpperCase()
    .replace(SEPARATORS, "")
    .replace(/[IL]/gu, "1")
    .replace(/O/gu, "0");
}

/**
 * What a code field shows for `text` (pure): a code is uppercased, read the
 * backend's way and grouped with one dash (after 5 for a friend code, after
 * 4 for a Space code) once it runs past the first group; a dash or space
 * typed right after a full first group stays, shown as that dash, so typing
 * the dash works (backspace takes it off again, one key at a time); anywhere
 * else a dash or space is only a separator and never shows. Anything longer
 * than the longest code shows without a dash; a long invite, or anything
 * else that cannot be a code, stays as typed.
 */
export function formatShortCodeInput(text: string, kind: ShortCodeKind): string {
  if (!CODE_TEXT.test(text)) return text;
  const characters = codeCharacters(text);
  if (characters.length > SHORT_CODE_LENGTH.friend) return characters;
  const group = SHORT_CODE_LENGTH[kind] / 2;
  if (characters.length < group) return characters;
  if (characters.length === group) {
    return ENDS_IN_SEPARATOR.test(text) ? `${characters}-` : characters;
  }
  return `${characters.slice(0, group)}-${characters.slice(group)}`;
}

/**
 * Where the caret belongs once a code field reformatted what was just typed (pure). `typed` is
 * what the field held right after the keystroke, `caret` where the caret stood in it, and
 * `shown` what `formatShortCodeInput` made of it. The caret keeps its place among the code's
 * characters: after as many of them as stood before it, so a character typed or deleted in the
 * middle leaves the caret beside it, not at the end. A separator typed right before the caret takes
 * it past the dash that shows in its place. Text the formatting left as it was keeps its caret.
 */
export function shortCodeCaret(typed: string, caret: number, shown: string): number {
  if (shown === typed) return caret;
  const before = typed.slice(0, caret);
  let remaining = codeCharacters(before).length;
  let at = 0;
  while (remaining > 0 && at < shown.length) {
    if (!SEPARATOR.test(shown.charAt(at))) remaining -= 1;
    at += 1;
  }
  if (ENDS_IN_SEPARATOR.test(before)) {
    while (at < shown.length && SEPARATOR.test(shown.charAt(at))) at += 1;
  }
  return at;
}

/** What a submitted invite field holds (pure). */
export type InviteInput =
  | { kind: "empty" }
  /** A code of a valid length, in its displayed form (the backend decides what it names). */
  | { kind: "code"; code: string }
  /** Code-like text that is not 8 or 10 characters: refused as `code_malformed` without a call. */
  | { kind: "malformed" }
  /** Anything else: a long invite or link, passed on trimmed for its own validation. */
  | { kind: "long"; text: string };

export function parseInviteInput(text: string): InviteInput {
  const trimmed = text.trim();
  if (trimmed === "") return { kind: "empty" };
  if (!CODE_TEXT.test(trimmed)) return { kind: "long", text: trimmed };
  const characters = codeCharacters(trimmed);
  if (characters.length === SHORT_CODE_LENGTH.friend) {
    return { kind: "code", code: `${characters.slice(0, 5)}-${characters.slice(5)}` };
  }
  if (characters.length === SHORT_CODE_LENGTH.space) {
    return { kind: "code", code: `${characters.slice(0, 4)}-${characters.slice(4)}` };
  }
  return { kind: "malformed" };
}

/** The short-code failures a code field shows in its own message line, not the dialog's. */
const INLINE_CODE_ERRORS = new Set([
  "code_malformed",
  "code_not_found",
  "code_expired",
  "code_unreachable",
  "code_wrong_kind",
]);

/** Whether a command's error code belongs in the code field's own line (pure). */
export function isInlineCodeError(code: string): boolean {
  return INLINE_CODE_ERRORS.has(code);
}
