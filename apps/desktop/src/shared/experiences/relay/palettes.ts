// Relay's palettes (design-system 4.6, 11.3; the mockup's PEOPLE colours).
// Each accent means one thing, so every Space shares the lime of "active":
// a door or place card is lime only while it is the place you are in. People
// get the mockup's identicon colours: the pattern (`ink`) in the person's
// colour on a flat ink tile mixed 15 % toward it (`a` and `b`, no gradient,
// `color-mix(in srgb, colour 15%, #0a0c08)`, precomputed). Every colour keeps
// at least 4.5:1 on the reading surface (#0c0d0b), where author names use it.

import type { PackPalette, PersonPalette } from "../../theme/themePack";

/** The lime of "you, active, delivered, direct". */
export const RELAY_LIME = "#d4ff00";

/** The mockup's thirteen person colours, in its order. */
export const RELAY_PERSON_COLOURS = [
  "#e4ff7a",
  "#ff8fb8",
  "#7fd6ff",
  "#ffb27a",
  "#bcaaff",
  "#7ff2c8",
  "#ffd66b",
  "#9cc8ff",
  "#ffa6a6",
  "#c8f08c",
  "#ff9edb",
  "#8fe0ff",
  "#ffc98a",
] as const;

/** Each colour's identicon tile: 15 % of it over #0a0c08. */
const TILES: Readonly<Record<(typeof RELAY_PERSON_COLOURS)[number], string>> = {
  "#e4ff7a": "#2b3019",
  "#ff8fb8": "#2f2022",
  "#7fd6ff": "#1c2a2d",
  "#ffb27a": "#2f2519",
  "#bcaaff": "#25242d",
  "#7ff2c8": "#1c2e25",
  "#ffd66b": "#2f2a17",
  "#9cc8ff": "#20282d",
  "#ffa6a6": "#2f2320",
  "#c8f08c": "#262e1c",
  "#ff9edb": "#2f2228",
  "#8fe0ff": "#1e2c2d",
  "#ffc98a": "#2f281c",
};

const PEOPLE: readonly PersonPalette[] = RELAY_PERSON_COLOURS.map((ink) => ({ a: TILES[ink], b: TILES[ink], ink }));

export const RELAY_DARK_PALETTE: PackPalette = {
  spaceAccents: [RELAY_LIME],
  people: PEOPLE,
};
