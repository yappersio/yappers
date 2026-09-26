// Night Transit palettes (design-system 4.2, the concept mockup
// docs/design/mockups/night/index.html). Every Space is a transit line: its
// line colour comes from `spaceAccents`, the mockup's five lines first
// (Tokyo neon, Istanbul sodium, Hub Dev violet, Night Owls pink, Film Club
// lime), then the design system's three extras. People are the mockup's
// gradient pairs with their name colours. Raw colours are allowed in this
// module (plan 6.6).

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { PackPalette } from "../../theme/themePack";
import { fnv1a32 } from "../../ui/art/seed";

/** The mockup's lines in order (`--line-tokyo` ... `--line-film`), then 4.2's extras. */
export const NIGHT_LINES = [
  "#45E3FF",
  "#FFA24C",
  "#AFA3FF",
  "#FF8FB8",
  "#B6EE7E",
  "#FFD166",
  "#7FD6FF",
  "#FF9F7F",
] as const;

/** The mockup's PEOPLE: `g` is the gradient (a to b), `c` the name colour. */
export const NIGHT_PEOPLE = [
  { a: "#0b4660", b: "#27b5d8", ink: "#86E6FF" },
  { a: "#541640", b: "#d64f8a", ink: "#FFA3C7" },
  { a: "#5e250c", b: "#e07a32", ink: "#FFBC80" },
  { a: "#1b421a", b: "#5fae41", ink: "#C2EC92" },
  { a: "#2a1f5e", b: "#7f6cf0", ink: "#BFB5FF" },
  { a: "#15345c", b: "#4686d8", ink: "#A3CCFF" },
  { a: "#252c78", b: "#7563f2", ink: "#EEF3FF" },
  { a: "#3a2440", b: "#9a5a8c", ink: "#FFB3A1" },
  { a: "#403018", b: "#b08a3c", ink: "#FFE08A" },
  { a: "#1a3a3a", b: "#3fa39a", ink: "#9FF0C8" },
] as const;

export const NIGHT_PALETTE: PackPalette = {
  spaceAccents: NIGHT_LINES,
  people: NIGHT_PEOPLE,
};

/** The line colours the two artworks ride on in the mockup (Tokyo neon, Istanbul sodium). */
const ARTWORK_LINE: Readonly<Record<"tokyo" | "istanbul", string>> = {
  tokyo: NIGHT_LINES[0],
  istanbul: NIGHT_LINES[1],
};

/**
 * A Space's line colour: the artwork's own line for the two artwork
 * places, else one of the other lines, stable per Space id.
 */
export function lineColor(spaceId: string, place: PlaceRef): string {
  if (place.kind === "artwork") return ARTWORK_LINE[place.id];
  const others = NIGHT_LINES.length - 2;
  return NIGHT_LINES[2 + (fnv1a32(`${spaceId}:line`) % others)];
}

/**
 * One person's palette entry, stable per account id: the unsalted index the
 * timeline's name colours use too (`people[fnv1a32(accountId) % length]`),
 * so a name and its avatar always pair.
 */
export function personOf(accountId: string): (typeof NIGHT_PEOPLE)[number] {
  return NIGHT_PEOPLE[fnv1a32(accountId) % NIGHT_PEOPLE.length];
}
