// Short codes as people type them (plan slice FF1, R-FRIEND-1). A friend
// code and a Space code are both 10 characters shown `XXXXX-XXXXX`, in
// Crockford base32 (0-9 and A-Z without I, L, O, U). The backend reads input
// forgivingly (uppercase, dashes and spaces dropped, I and L as 1, O as 0);
// these helpers do the same for what the field shows while the person types,
// and tell a code from a long invite or a permanent friend code
// (`hubfriend2:`, `yapinvite1:`, `yapjoin1:`, `yapcode1:`), which always
// carries a colon and is left exactly as pasted. Besides the plain dash and
// space they take the ones a paste brings (en and em dashes, the
// non-breaking hyphen, the no-break space), which the backend itself would
// refuse: a code always goes out in its displayed form.

/** A short code's length, shown as two groups of 5. */
export const SHORT_CODE_LENGTH = 10;
const GROUP = SHORT_CODE_LENGTH / 2;

/** What a permanent friend code starts with (`hub_crypto::PERMANENT_CODE_PREFIX`). */
export const PERMANENT_CODE_PREFIX = "yapcode1:";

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
 * backend's way and grouped with one dash after 5 once it runs past the
 * first group; a dash or space
 * typed right after a full first group stays, shown as that dash, so typing
 * the dash works (backspace takes it off again, one key at a time); anywhere
 * else a dash or space is only a separator and never shows. Anything longer
 * than the longest code shows without a dash; a long invite, or anything
 * else that cannot be a code, stays as typed.
 */
export function formatShortCodeInput(text: string): string {
  if (!CODE_TEXT.test(text)) return text;
  const characters = codeCharacters(text);
  if (characters.length > SHORT_CODE_LENGTH) return characters;
  if (characters.length < GROUP) return characters;
  if (characters.length === GROUP) {
    return ENDS_IN_SEPARATOR.test(text) ? `${characters}-` : characters;
  }
  return `${characters.slice(0, GROUP)}-${characters.slice(GROUP)}`;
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
  /** Code-like text that is not 10 characters: refused as `code_malformed` without a call. */
  | { kind: "malformed" }
  /** Anything else: a long invite, link or permanent code, passed on trimmed for its own validation. */
  | { kind: "long"; text: string };

export function parseInviteInput(text: string): InviteInput {
  const trimmed = text.trim();
  if (trimmed === "") return { kind: "empty" };
  if (!CODE_TEXT.test(trimmed)) return { kind: "long", text: trimmed };
  const characters = codeCharacters(trimmed);
  if (characters.length === SHORT_CODE_LENGTH) {
    return { kind: "code", code: `${characters.slice(0, GROUP)}-${characters.slice(GROUP)}` };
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
  "code_target_changed",
  "own_friend_code",
]);

/** Whether a command's error code belongs in the code field's own line (pure). */
export function isInlineCodeError(code: string): boolean {
  return INLINE_CODE_ERRORS.has(code);
}
