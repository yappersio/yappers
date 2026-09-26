// Avatar initials (design-system 11.3): the first grapheme of the first two
// words of the display name, uppercased per locale (so a Turkish "i" becomes
// a dotted capital). A name without words has no initials; the avatar then
// shows the first two characters of the account id prefix in the mono
// family (`idInitials`).

const LETTER_OR_NUMBER = /[\p{L}\p{N}]/u;

function firstGrapheme(word: string, locale: string): string {
  const segmenter = new Intl.Segmenter(locale, { granularity: "grapheme" });
  for (const { segment } of segmenter.segment(word)) {
    if (LETTER_OR_NUMBER.test(segment)) return segment;
  }
  return "";
}

/** The segmenters and the answers are cached: avatars ask on every render. */
const MAX_CACHED_INITIALS = 512;
const initialsCache = new Map<string, string>();
const wordSegmenters = new Map<string, Intl.Segmenter>();

function wordSegmenter(locale: string): Intl.Segmenter {
  let segmenter = wordSegmenters.get(locale);
  if (segmenter === undefined) {
    segmenter = new Intl.Segmenter(locale, { granularity: "word" });
    wordSegmenters.set(locale, segmenter);
  }
  return segmenter;
}

/** Up to two initials of a display name; empty when the name has no words. */
export function initials(name: string, locale: string): string {
  // A locale tag never holds "|", so the key splits unambiguously.
  const key = `${locale}|${name}`;
  const cached = initialsCache.get(key);
  if (cached !== undefined) return cached;
  const value = computeInitials(name, locale);
  if (initialsCache.size >= MAX_CACHED_INITIALS) {
    const oldest = initialsCache.keys().next().value;
    if (oldest !== undefined) initialsCache.delete(oldest);
  }
  initialsCache.set(key, value);
  return value;
}

function computeInitials(name: string, locale: string): string {
  const segmenter = wordSegmenter(locale);
  const found: string[] = [];
  for (const segment of segmenter.segment(name)) {
    if (found.length === 2) break;
    if (!segment.isWordLike) continue;
    const grapheme = firstGrapheme(segment.segment, locale);
    if (grapheme !== "") found.push(grapheme);
  }
  return found.join("").toLocaleUpperCase(locale);
}

/** The fallback for an unknown name: the first two characters of the account id. */
export function idInitials(accountId: string): string {
  return [...accountId.replace(/[^\p{L}\p{N}]/gu, "")].slice(0, 2).join("").toUpperCase();
}
