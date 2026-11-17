// Lookup codes inside message text (plan slice FF1): a raw `YAPPERS:` code or
// the `yapp.contact/#` link spelling is a capability -- it may let anyone add a
// friend, join a Space or spend an invite -- so no preview or notice may show
// it. The code field itself drops whitespace anywhere before reading a code
// (`shortCode.ts`), so a pasted code may carry spaces inside its prefix; and a
// code can arrive glued to the word before it. Both spellings are still whole
// codes and are replaced by words.

import {
  PERMANENT_CODE_BODY_LENGTH,
  PERMANENT_CODE_PREFIX,
  SHARE_LINK_HOST,
  isLookupCodeBody,
} from "../shortCodes/shortCode";

/** A lookup code's body character, as a message may spell it. */
const CODE_BODY_CHARACTER = /[A-Za-z0-9]/u;
/** What may stand between a code's groups (as in `shortCode.ts`). */
const CODE_SEPARATOR = /[\s\-\u2010-\u2015\u2212]/u;

function escaped(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

/**
 * `text` as a pattern that also accepts whitespace between any two of its
 * characters: the code field drops whitespace before it checks the prefix, so
 * `YAPPERS :` and `YAP PERS:` are the same code as `YAPPERS:`.
 */
function spaced(text: string): string {
  return [...text].map((character) => escaped(character)).join("\\s*");
}

const CODE_PREFIX = new RegExp(spaced(PERMANENT_CODE_PREFIX), "giu");
const CODE_LINK_PREFIX = new RegExp(
  `(?:${spaced("https://")}|${spaced("http://")})?${spaced(`${SHARE_LINK_HOST}/#`)}` +
    `(?:${spaced(PERMANENT_CODE_PREFIX)})?`,
  "giu",
);

/**
 * Where the lookup code whose body starts at `start` ends, or null when no whole code follows (a
 * cut or mistyped paste). The body may be in any case and grouped with spaces, dashes or the
 * Unicode hyphens; a trailing separator is not part of it.
 */
function lookupCodeEnd(text: string, start: number): number | null {
  let at = start;
  let body = "";
  let end = start;
  while (at < text.length && body.length < PERMANENT_CODE_BODY_LENGTH) {
    const character = text.charAt(at);
    if (CODE_BODY_CHARACTER.test(character)) {
      body += character;
      at += 1;
      end = at;
    } else if (CODE_SEPARATOR.test(character)) {
      at += 1;
    } else {
      return null;
    }
  }
  // A code's body is exactly 26 characters: a longer run is some other text, not a cut code.
  if (end < text.length && CODE_BODY_CHARACTER.test(text.charAt(end))) return null;
  return isLookupCodeBody(body.toUpperCase()) ? end : null;
}

/** `text` with each whole code behind `prefix` replaced by `label`; other text stays as it is. */
function withoutPrefixedCodes(text: string, prefix: RegExp, label: string): string {
  let out = "";
  let cursor = 0;
  for (const match of text.matchAll(prefix)) {
    const start = match.index;
    if (start < cursor) continue;
    const end = lookupCodeEnd(text, start + match[0].length);
    if (end === null) continue;
    out += `${text.slice(cursor, start)}${label}`;
    cursor = end;
  }
  return `${out}${text.slice(cursor)}`;
}

export interface LookupCodeLabels {
  /** What a raw `YAPPERS:` code becomes; it may name a friend or a Space. */
  code: string;
  /** What the `yapp.contact/#` link becomes: the old friend-code link's words. */
  friendCode: string;
}

/**
 * `text` with every lookup code read as words: a raw code becomes `labels.code` (a Space invite in
 * a channel, a plain code in a direct chat where it may name either), and the `yapp.contact/#` link
 * spelling -- with or without a scheme -- becomes `labels.friendCode`.
 */
export function withoutLookupCodes(text: string, labels: LookupCodeLabels): string {
  const withoutLinks = withoutPrefixedCodes(text, CODE_LINK_PREFIX, labels.friendCode);
  return withoutPrefixedCodes(withoutLinks, CODE_PREFIX, labels.code);
}
