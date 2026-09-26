// Open Sky's palettes (design-system 4.1, 11.3; the mockup's HUES and art
// palette, docs/design/mockups/sky/index.html). People get the mockup's
// twelve avatar hues: a two-stop gradient (`a` the light stop, `b` the deep
// one) and the initials colour. Space accents come from the artworks' ramps
// (sky, terra, the Bosphorus teal, green, amber, plum, rose); every accent
// keeps at least 4.5:1 on its look's reading surface, where it may be text
// (art.test.ts checks it with P1A's contrast helpers).

import type { PackPalette, PersonPalette } from "../../theme/themePack";

/** The mockup's person hues (`HUES`), in its order: light stop, deep stop, initials. */
export const SKY_PEOPLE: readonly PersonPalette[] = [
  { a: "#ec9270", b: "#b5452a", ink: "#ffffff" },
  { a: "#56c4c0", b: "#15727a", ink: "#ffffff" },
  { a: "#f7d377", b: "#d58a18", ink: "#3a2606" },
  { a: "#86b8f0", b: "#2f6fc0", ink: "#ffffff" },
  { a: "#6f8fcc", b: "#1f3f73", ink: "#fff6df" },
  { a: "#f09aae", b: "#a8405b", ink: "#ffffff" },
  { a: "#86d6a6", b: "#1d7249", ink: "#ffffff" },
  { a: "#bda6ea", b: "#6a4fb4", ink: "#ffffff" },
  { a: "#ecd9ae", b: "#b08a4c", ink: "#33250a" },
  { a: "#a9b8cd", b: "#52658a", ink: "#ffffff" },
  { a: "#f4a283", b: "#b04b28", ink: "#ffffff" },
  { a: "#7fd0e0", b: "#1a6d88", ink: "#ffffff" },
];

/** Daylight accents: the deep stops of the artworks' ramps (4.5:1 or better on white). */
export const SKY_LIGHT_ACCENTS = [
  "#2f6fc0",
  "#b5452a",
  "#1a7a80",
  "#146b43",
  "#8a5208",
  "#6a4fb4",
  "#a8405b",
] as const;

/** Dusk accents: the light stops of the same ramps (4.5:1 or better on #111a2e). */
export const SKY_DARK_ACCENTS = [
  "#7aaae4",
  "#ec9270",
  "#56c4c0",
  "#86d6a6",
  "#f7d377",
  "#bda6ea",
  "#f09aae",
] as const;

export const SKY_PALETTES: { "sky-light": PackPalette; "sky-dark": PackPalette } = {
  "sky-light": { spaceAccents: SKY_LIGHT_ACCENTS, people: SKY_PEOPLE },
  "sky-dark": { spaceAccents: SKY_DARK_ACCENTS, people: SKY_PEOPLE },
};
