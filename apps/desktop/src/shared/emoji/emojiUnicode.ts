// Unicode 17 sequence recognition uses a maintained pattern, independent of the OS's Unicode tables.
import EMOJI_PATTERN from "emojibase-regex/emoji-loose";

import { EMOJI_TEXT_PRESENTATION } from "./emojiTextPresentation17";

const WHOLE_EMOJI = new RegExp(`^(?:${EMOJI_PATTERN.source})$`);
// Compiled once (the pattern is ~13 KB); `splitEmojiText` resets `lastIndex` before each scan.
const EMOJI_SEARCH = new RegExp(EMOJI_PATTERN.source, "g");
export interface EmojiLookup { byHexcode: ReadonlyMap<string, unknown> }
export type EmojiTextPart = { kind: "text" | "emoji"; value: string };

export function normalizedHexcode(hexcode: string): string {
  return hexcode.toUpperCase().split("-").filter((point) => point !== "FE0F")
    .map((point) => parseInt(point, 16).toString(16).toUpperCase().padStart(4, "0")).join("-");
}

export function normalizedEmojiHex(value: string): string {
  return normalizedHexcode([...value].map((point) => point.codePointAt(0)!.toString(16)).join("-"));
}

export function isEmojiGlyph(value: string, catalog?: EmojiLookup | null): boolean {
  if (value.includes("\uFE0E") || !WHOLE_EMOJI.test(value)) return false;
  const points = [...value];
  const code = points[0]?.codePointAt(0) ?? 0;
  if (points.length === 1 && code >= 0x1f1e6 && code <= 0x1f1ff) return false;
  const key = normalizedEmojiHex(value);
  if (points.length === 1 && EMOJI_TEXT_PRESENTATION.has(key)) return false;
  return catalog == null || catalog.byHexcode.has(key);
}

function continuation(point: string): boolean {
  const code = point.codePointAt(0) ?? 0;
  return code === 0x200d || code === 0xfe0e || code === 0x20e3 ||
    (code >= 0xe0020 && code <= 0xe007f) || (code >= 0x1f3fb && code <= 0x1f3ff);
}

/** Text/code/link callers decide where decoration belongs; this helper never changes its raw text. */
export function splitEmojiText(text: string): readonly EmojiTextPart[] {
  const parts: EmojiTextPart[] = [];
  let cursor = 0;
  EMOJI_SEARCH.lastIndex = 0;
  for (let match = EMOJI_SEARCH.exec(text); match !== null; match = EMOJI_SEARCH.exec(text)) {
    const start = match.index;
    const end = start + match[0].length;
    if (end === start) {
      EMOJI_SEARCH.lastIndex += 1;
      continue;
    }
    const after = String.fromCodePoint(text.codePointAt(end) ?? 0);
    const previous = start > 0 ? text[start - 1] : "";
    if (!isEmojiGlyph(match[0]) || continuation(after) || previous === "\u200d") continue;
    if (start > cursor) parts.push({ kind: "text", value: text.slice(cursor, start) });
    parts.push({ kind: "emoji", value: match[0] });
    cursor = end;
  }
  if (cursor < text.length) parts.push({ kind: "text", value: text.slice(cursor) });
  return parts;
}

export function emojiOnlyCount(text: string, catalog?: EmojiLookup | null): number | null {
  const parts = splitEmojiText(text);
  let count = 0;
  for (const part of parts) {
    if (part.kind === "text") { if (part.value.trim() !== "") return null; }
    else { if (!isEmojiGlyph(part.value, catalog)) return null; count += 1; }
  }
  return count > 0 ? count : null;
}
