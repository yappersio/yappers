// Codes as people type or paste them (plan slice FF1, R-FRIEND-1). The daily
// friend code is 10 characters shown `XXXXX-XXXXX`, in Crockford base32 (0-9
// and A-Z without I, L, O, U). The backend reads input forgivingly
// (uppercase, dashes and spaces dropped, I and L as 1, O as 0); these helpers
// do the same for what the field shows while the person types. The one-line
// lookup code -- a permanent friend code, a Space join or invite code -- is
// `YAPPERS:` and 26 base32 characters, read in any case with whitespace
// anywhere and handed on in its canonical form (`hub_core::friend_code`). A
// long invite (`hubfriend1:`, `yapinvite1:`, `yapjoin1:`) always carries a
// colon and is left exactly as pasted. Besides the plain dash and space they
// take the ones a paste brings (en and em dashes, the non-breaking hyphen, the
// no-break space), which the backend itself would refuse: a code always goes
// out in its displayed form.
//
// Every shared code rides in the fragment of one link,
// `https://yapp.contact/#` (owner decision 2026-11-17): a short code as
// `XXXXX-XXXXX`, a lookup code as its 26-character body (no `YAPPERS:`), and
// a long invite exactly as it stands. A fragment never reaches a server, so
// Space names and device addresses stay out of server logs. Nothing is
// percent-encoded: every character of every code form is one a fragment
// carries as it is. A Space code is shared as `https://yapp.contact/space#`
// instead: a friend code and a Space code look alike, so the path tells the
// page and the app that the code joins a Space.

/** A short code's length, shown as two groups of 5. */
export const SHORT_CODE_LENGTH = 10;
const GROUP = SHORT_CODE_LENGTH / 2;

/** What a lookup code starts with (`hub_core::friend_code::PERMANENT_CODE_PREFIX`). */
export const PERMANENT_CODE_PREFIX = "YAPPERS:";
/** The shared link's host, as it may appear with or without a scheme (any case). */
export const SHARE_LINK_HOST = "yapp.contact";
/** Its link spelling: the raw code rides in the fragment, which no server receives. */
const SHARE_LINK_PREFIX = `https://${SHARE_LINK_HOST}/#`;
/** A Space code's link spelling: the `/space` page, the code still in the fragment. */
const SPACE_SHARE_LINK_PREFIX = `https://${SHARE_LINK_HOST}/space#`;
/** The base32 body's length: 128 bits. */
export const PERMANENT_CODE_BODY_LENGTH = 26;
/** 26 base32 characters whose last leaves the two unused bits zero. */
const LOOKUP_BODY = /^[A-Z2-7]{25}[AEIMQUY4]$/u;
const SHARE_LINK = /^(?:https?:\/\/)?yapp\.contact\/(?:space\/?)?#(.*)$/iu;
const SPACE_SHARE_LINK = /^(?:https?:\/\/)?yapp\.contact\/space\/?#/iu;
const CONTROL = /[\u0000-\u001f\u007f]/u;

/** Whether `body` is a lookup code's 26-character base32 body (pure). */
export function isLookupCodeBody(body: string): boolean {
  return body.length === PERMANENT_CODE_BODY_LENGTH && LOOKUP_BODY.test(body);
}

/**
 * The link `code` is shared as (pure): `https://yapp.contact/#<raw code>`. A
 * lookup code loses its `YAPPERS:` prefix, so the fragment is the 26-character
 * body; every other form -- a short code, a long invite -- rides exactly as it
 * stands. Nothing is encoded.
 */
export function shareLinkFor(code: string): string {
  const body = code.toUpperCase().startsWith(PERMANENT_CODE_PREFIX)
    ? code.slice(PERMANENT_CODE_PREFIX.length)
    : code;
  return `${SHARE_LINK_PREFIX}${body}`;
}

/**
 * The link a Space code (a lookup code, or a long invite or join link) is shared as (pure):
 * `https://yapp.contact/space#<raw code>`, spelled as {@link shareLinkFor} spells the fragment.
 */
export function spaceShareLinkFor(code: string): string {
  return `${SPACE_SHARE_LINK_PREFIX}${shareLinkFor(code).slice(SHARE_LINK_PREFIX.length)}`;
}

/** Whether `text` is a `yapp.contact/space` link: its code joins a Space (pure). */
export function isSpaceShareLink(text: string): boolean {
  return SPACE_SHARE_LINK.test(text.trim());
}

/**
 * The raw code `text` carries when it is a `yapp.contact` link (pure): the
 * fragment as it stands, `""` for an empty fragment, or null when `text` is no
 * such link. The scheme and host are read in any case and may be left off.
 * Surrounding whitespace is trimmed; nothing inside the code is dropped.
 */
export function shareCodeFromLink(text: string): string | null {
  const match = SHARE_LINK.exec(text.trim());
  if (match === null || CONTROL.test(match[1]!)) return null;
  return match[1]!;
}

/**
 * The lookup code `text` spells (pure): `{ code }` for the `YAPPERS:` prefix,
 * `code` being the canonical code or null when what follows the prefix is no
 * valid code (a cut, long or mistyped paste); null when `text` is no lookup
 * code at all.
 */
function lookupCode(text: string): { code: string | null } | null {
  if (text.length > 128) return null;
  const compact = text.replace(/\s/gu, "").toUpperCase();
  // `yappers://` is the app's own open-intent scheme, not a code.
  if (compact.startsWith(`${PERMANENT_CODE_PREFIX}//`)) return null;
  if (!compact.startsWith(PERMANENT_CODE_PREFIX)) return null;
  const body = compact.slice(PERMANENT_CODE_PREFIX.length);
  return { code: isLookupCodeBody(body) ? `${PERMANENT_CODE_PREFIX}${body}` : null };
}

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
  /**
   * A code of a valid shape, in its displayed form: a daily code `XXXXX-XXXXX` or a lookup code
   * `YAPPERS:...` (the backend decides what it names).
   */
  | { kind: "code"; code: string }
  /** Code-like text of a wrong length or alphabet: refused as `code_malformed` without a call. */
  | { kind: "malformed" }
  /** Anything else: a long invite or link, passed on trimmed for its own validation. */
  | { kind: "long"; text: string };

/** The submission a raw code or invite (already unwrapped from its link) holds. */
function parseInviteText(text: string): InviteInput {
  const trimmed = text.trim();
  if (trimmed === "") return { kind: "malformed" };
  const lookup = lookupCode(trimmed);
  if (lookup !== null) return lookup.code === null ? { kind: "malformed" } : { kind: "code", code: lookup.code };
  // A link's permanent form carries the 26-character body alone.
  const body = trimmed.toUpperCase();
  if (isLookupCodeBody(body)) {
    return { kind: "code", code: `${PERMANENT_CODE_PREFIX}${body}` };
  }
  if (!CODE_TEXT.test(trimmed)) return { kind: "long", text: trimmed };
  const characters = codeCharacters(trimmed);
  if (characters.length === SHORT_CODE_LENGTH) {
    return { kind: "code", code: `${characters.slice(0, GROUP)}-${characters.slice(GROUP)}` };
  }
  return { kind: "malformed" };
}

export function parseInviteInput(text: string): InviteInput {
  const trimmed = text.trim();
  if (trimmed === "") return { kind: "empty" };
  const linked = shareCodeFromLink(trimmed);
  return parseInviteText(linked ?? trimmed);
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
  // #224: now only an unusable invite, so it belongs under the code field.
  "member_friend_code_unavailable",
]);

/** Whether a command's error code belongs in the code field's own line (pure). */
export function isInlineCodeError(code: string): boolean {
  return INLINE_CODE_ERRORS.has(code);
}
