// Mention detection (plan slice T5). A message mentions the reader when its text holds "@" and the
// reader's display name: the profile name, or the name the reader signed for the Space. Message
// text is plain text (no mention markup exists), so this is a text match: whole name, in either
// case and ignoring accents (a typed "@cagri" mentions a name written with a cedilla, a breve and
// the Turkish dotless i, which counts as an i), at word boundaries. "mail@caner.test" holds
// "@caner" but is an address, not a mention, and "@Canerlar" names someone else. A suffix after an
// apostrophe ("@Caner'e") still counts.

const MARKS = /\p{M}/gu;
const DOTLESS_I = /\u{131}/gu;
/** Text ending in a word character or a period: an "@" after it is inside an address, no mention. */
export const WORD_BEFORE = /[\p{L}\p{N}_.]$/u;
const WORD_AFTER = /^[\p{L}\p{N}_]/u;
/** A name shorter than this cannot be a mention: "@a" is too often something else. */
const MIN_NAME_LENGTH = 2;

/** Lower case without accents or combining marks, whitespace runs folded to one space. */
export function fold(value: string): string {
  return value
    .normalize("NFD")
    .replace(MARKS, "")
    .replace(DOTLESS_I, "i")
    .toLowerCase()
    .replace(/\s+/gu, " ")
    .trim();
}

/** Whether `text` mentions `name`. */
export function mentionsName(text: string, name: string): boolean {
  const target = fold(name);
  if (target.length < MIN_NAME_LENGTH) return false;
  const haystack = fold(text);
  const needle = `@${target}`;
  let from = 0;
  for (;;) {
    const at = haystack.indexOf(needle, from);
    if (at < 0) return false;
    const before = haystack.slice(0, at);
    const after = haystack.slice(at + needle.length);
    if (!WORD_BEFORE.test(before) && !WORD_AFTER.test(after)) return true;
    from = at + 1;
  }
}

/** Whether `text` mentions any of `names` (blank and missing names are skipped). */
export function mentionsAny(text: string, names: readonly (string | null | undefined)[]): boolean {
  return names.some((name) => name !== null && name !== undefined && mentionsName(text, name));
}
