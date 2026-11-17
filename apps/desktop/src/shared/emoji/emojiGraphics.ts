// The pinned Twemoji drawings as files (scripts/build-emoji-graphics.mjs): one SVG per
// emoji, generated at build time from @iconify-json/twemoji. A glyph asks for its own
// file by hexcode, so the page loads and caches only the drawings it shows; the module
// itself holds no artwork.

import { EMOJI_GRAPHIC_HEXES } from "virtual:emoji-graphics";

import { normalizedEmojiHex } from "./emojiUnicode";

const BASE = import.meta.env.BASE_URL.endsWith("/")
  ? import.meta.env.BASE_URL
  : `${import.meta.env.BASE_URL}/`;
const DRAWINGS = new Set(EMOJI_GRAPHIC_HEXES);

/** The drawing file for `char`, or null when Twemoji has none (the Unicode text shows instead). */
export function emojiGraphicUrl(char: string): string | null {
  const hex = char === "" ? "" : normalizedEmojiHex(char);
  return hex !== "" && DRAWINGS.has(hex) ? `${BASE}emoji/${hex}.svg` : null;
}

/** Isolated tone/hair components have no Twemoji drawing; their labelled controls use swatches. */
export function emojiComponentSwatch(char: string): string | null {
  switch (normalizedEmojiHex(char)) {
    case "1F3FB": return "#f7dece";
    case "1F3FC": return "#f3d2a2";
    case "1F3FD": return "#d5ab88";
    case "1F3FE": return "#af7e57";
    case "1F3FF": return "#7c533e";
    case "1F9B0": return "#d35f2b";
    case "1F9B1": return "#704b36";
    case "1F9B2": return "#e5bb98";
    case "1F9B3": return "#e6e7e8";
    default: return null;
  }
}
