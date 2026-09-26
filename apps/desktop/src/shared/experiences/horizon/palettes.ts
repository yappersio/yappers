// Horizon's palettes (design-system 4.4, 11.3; the mockup's person registry
// `P` and environment palette, docs/design/mockups/horizon/index.html).
// People get the mockup's twenty avatar gradients: the light stop (`a`), the
// deep stop (`b`) and white initials. Space accents are the light signal and
// environment colours of the look (atmosphere, ember, the Bosphorus teal,
// sun-gold, lilac, green, rose, haze); every one keeps at least 4.5:1 on the
// smoked glass's solid twin (#0d1830), where it may be text (art.test.ts
// checks it with P1A's contrast helpers).

import type { PackPalette, PersonPalette } from "../../theme/themePack";

/** The mockup's person gradients (`P[...].g`), in its order; initials are white. */
export const HORIZON_PEOPLE: readonly PersonPalette[] = [
  { a: "#7fc4ff", b: "#2b63c9", ink: "#ffffff" },
  { a: "#ff9db3", b: "#b8375e", ink: "#ffffff" },
  { a: "#66d9cf", b: "#17707c", ink: "#ffffff" },
  { a: "#f7c77e", b: "#b8702a", ink: "#ffffff" },
  { a: "#b9a6ff", b: "#5a3cc4", ink: "#ffffff" },
  { a: "#8ee0a0", b: "#237f4d", ink: "#ffffff" },
  { a: "#ffb595", b: "#c9543a", ink: "#ffffff" },
  { a: "#a9bcff", b: "#3e58c8", ink: "#ffffff" },
  { a: "#f2a6de", b: "#9c3689", ink: "#ffffff" },
  { a: "#9fe6f2", b: "#2a7f9c", ink: "#ffffff" },
  { a: "#e8d08a", b: "#8f7424", ink: "#ffffff" },
  { a: "#b6c3d6", b: "#52627c", ink: "#ffffff" },
  { a: "#ffb0a0", b: "#c2483f", ink: "#ffffff" },
  { a: "#c7b1ff", b: "#6b48c9", ink: "#ffffff" },
  { a: "#8ed8ff", b: "#1e6fa8", ink: "#ffffff" },
  { a: "#a6f0c6", b: "#2a8c5f", ink: "#ffffff" },
  { a: "#ffd39a", b: "#c27a1f", ink: "#ffffff" },
  { a: "#ffc2a8", b: "#c45c45", ink: "#ffffff" },
  { a: "#b8d0ff", b: "#44649e", ink: "#ffffff" },
  { a: "#f9b4d3", b: "#a8406f", ink: "#ffffff" },
];

/** Space accents: atmosphere, ember, Bosphorus, sun-gold, lilac, green, rose, haze. */
export const HORIZON_ACCENTS = [
  "#8fd1ff",
  "#ff9d6c",
  "#66d9cf",
  "#f7c77e",
  "#b9a6ff",
  "#8ee0a0",
  "#ff9db3",
  "#afcbeb",
] as const;

export const HORIZON_PALETTES: { "horizon-dark": PackPalette } = {
  "horizon-dark": { spaceAccents: HORIZON_ACCENTS, people: HORIZON_PEOPLE },
};

/** The person palette of an account (11.3: `people[fnv1a32(seed) % n]`). */
export function personPalette(hash: number): PersonPalette {
  return HORIZON_PEOPLE[hash % HORIZON_PEOPLE.length];
}
