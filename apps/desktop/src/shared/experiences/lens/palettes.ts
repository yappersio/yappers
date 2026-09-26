// Aperture's palettes (design-system 4.3, 11.3; the mockup's tokens and
// person scenes). A person's colours are the first and last sky stops of
// their scene (the mockup's `SCENES`, art/scenes.ts, in its order), so a
// person's colour and their lens agree; names stay ink (the mockup sets
// every author in `--c-ink-1`). Space accents are the mockup's signal inks
// (blue, live green, relay amber, danger red, graphite), each at least
// 4.5:1 on its look's reading surface, where it may be text (art.test.ts
// checks it with P1A's contrast helpers). Kept free of the scenes
// themselves: the manifest loads this module with the app.

import type { PackPalette, PersonPalette } from "../../theme/themePack";

/** The person scenes' skies, in the mockup's `SCENES` order (deniz to elif). */
export const LENS_PERSON_SKIES: readonly (readonly [top: string, bottom: string])[] = [
  ["#5F9BEA", "#D8E8FB"],
  ["#5E62B9", "#FFC592"],
  ["#4E8BDD", "#CFE2FA"],
  ["#8FD0B4", "#F1FAF4"],
  ["#8FA9CF", "#E7ECF4"],
  ["#6FA5EC", "#DDEBFB"],
  ["#EE8B70", "#FBD9A6"],
  ["#B9AEEA", "#F1EEFC"],
  ["#FFA99A", "#FFE5DA"],
  ["#0E2340", "#23577A"],
  ["#FF8E70", "#FFDDB0"],
  ["#F0CD94", "#FBEBD0"],
  ["#86BFF3", "#E6F2FC"],
  ["#A9D5F5", "#F1F8FE"],
];

export const LENS_PEOPLE: readonly PersonPalette[] = LENS_PERSON_SKIES.map(([a, b]) => ({ a, b, ink: "#ffffff" }));

/** Paper: the signal inks (`--c-accent-ink`, `--c-live-ink`, `--c-relay-ink`, `--c-danger-ink`, `--c-ink-2`). */
export const LENS_LIGHT_ACCENTS = ["#2349b5", "#157a41", "#8a5300", "#b8261b", "#43474f"] as const;

/** Graphite: the same signals as the dark look's inks (4.5:1 or better on #1a1b1e). */
export const LENS_DARK_ACCENTS = ["#9db8ff", "#5fe096", "#f6c56a", "#ff8a80", "#b8bbc2"] as const;

export const LENS_PALETTES: { "lens-light": PackPalette; "lens-dark": PackPalette } = {
  "lens-light": { spaceAccents: LENS_LIGHT_ACCENTS, people: LENS_PEOPLE },
  "lens-dark": { spaceAccents: LENS_DARK_ACCENTS, people: LENS_PEOPLE },
};
