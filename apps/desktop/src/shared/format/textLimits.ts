// Text lengths the way the backend counts them: UTF-8 bytes for wire-bounded names, Unicode
// scalar values (code points) for message characters. A Turkish letter like "ş" is one character
// and two bytes; an emoji is one character, two UTF-16 units and four bytes.

const encoder = new TextEncoder();

/**
 * `hub_core::limits::MESSAGE_TEXT_CHARS`: a new message's text, in a DM, a Space or a group, has
 * at most this many characters; the composer's counter shows from {@link MESSAGE_COUNTER_FROM}.
 */
export const MESSAGE_TEXT_MAX_CHARACTERS = 4_000;
export const MESSAGE_COUNTER_FROM = 3_600;

/** `text`'s length in UTF-8 bytes. */
export function utf8ByteLength(text: string): number {
  return encoder.encode(text).length;
}

/** `text`'s length in Unicode scalar values, what Rust's `str::chars().count()` gives. */
export function characterLength(text: string): number {
  return Array.from(text).length;
}

/** The longest start of `text` that fits `maxBytes` UTF-8 bytes, never splitting a character. */
export function clampUtf8Bytes(text: string, maxBytes: number): string {
  if (utf8ByteLength(text) <= maxBytes) return text;
  let bytes = 0;
  let end = 0;
  for (const character of text) {
    const size = utf8ByteLength(character);
    if (bytes + size > maxBytes) break;
    bytes += size;
    end += character.length;
  }
  return text.slice(0, end);
}

/** The longest start of `text` with at most `maxCharacters` characters. */
export function clampCharacters(text: string, maxCharacters: number): string {
  let count = 0;
  let end = 0;
  for (const character of text) {
    if (count === maxCharacters) return text.slice(0, end);
    count += 1;
    end += character.length;
  }
  return text;
}
