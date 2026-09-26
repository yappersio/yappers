// Pixel City's palettes (design-system 4.5, 11.3, 11.7; the mockup's
// PEOPLE colours). People are 12 x 12 sprites. By owner decision D18 a
// sprite is composed from non-identity traits only, and every sprite of a
// look has the one stylised skin tone below (a warm cream by day, a
// lamp-lit tone at night, both from the Pixel palette), so a hash never
// gives a real person a skin tone. Hair colours come from a fantasy palette
// (teal, lilac, coral, sky, silver, gold); tops, accessories and the
// background tile add the rest. Authors are written in ink (the mockup's
// `.who`), so the people palette's `ink` is the look's author colour and
// `a`/`b` are the person's tile.

import type { LookId } from "../../theme/experiences";
import type { PackPalette, PersonPalette } from "../../theme/themePack";

export type PixelLook = Extract<LookId, "pixel-light" | "pixel-dark">;

/** The one skin tone of each look (lit and shade), the eyes, the mouth and the accessories' ink. */
export const SPRITE_SKIN: Readonly<
  Record<PixelLook, { skin: string; shade: string; eyes: string; mouth: string; gear: string; lens: string }>
> = {
  // cloud-200 and cloud-300 by day
  "pixel-light": { skin: "#f8eac6", shade: "#ead6ad", eyes: "#0d2130", mouth: "#b5533c", gear: "#193040", lens: "#7d93a6" },
  // lamp light by night
  "pixel-dark": { skin: "#f2cf8f", shade: "#d4a95f", eyes: "#0c1a33", mouth: "#a4473a", gear: "#0c1a33", lens: "#8fa6b8" },
};

/** The fantasy hair colours: teal, lilac, coral, sky, silver, gold (each with its shade). */
export const HAIR_COLOURS: ReadonlyArray<{ hair: string; shade: string }> = [
  { hair: "#1d7482", shade: "#155f6b" },
  { hair: "#9a86d6", shade: "#6b5bb5" },
  { hair: "#e0735a", shade: "#bf5f3f" },
  { hair: "#3f86c8", shade: "#2b70b1" },
  { hair: "#aebfcc", shade: "#7f95a5" },
  { hair: "#d8a13a", shade: "#c48a12" },
];

/** Tops and caps (eight): the mockup's people's clothing colours. */
export const TOP_COLOURS = ["#2b70b1", "#c8442b", "#1d7482", "#c9861d", "#6b5bb5", "#2f9a5d", "#3f5a6d", "#b8437a"] as const;

/** The background tiles behind a sprite, by look (the mockup's `'.'` colours by day). */
export const TILE_COLOURS: Readonly<Record<PixelLook, readonly string[]>> = {
  "pixel-light": ["#c3ddf3", "#fde4dc", "#d5eff1", "#fff0c9", "#e7e1f7", "#d9f4e2", "#e4ecf2", "#fbe0ea"],
  "pixel-dark": ["#163a55", "#3a2330", "#133f46", "#3a321c", "#2a2548", "#15392a", "#1e3a52", "#3a2236"],
};

/** Space accents: the landmark colours (vermilion, sky, sea, amber, terracotta, go green). */
const SPACE_ACCENTS = ["#c8442b", "#2b70b1", "#1d7482", "#b87800", "#bf5f3f", "#1e9f52"] as const;
const SPACE_ACCENTS_DARK = ["#e8704f", "#63a2dc", "#4fb3c0", "#eba21c", "#e08a66", "#22b35c"] as const;

function people(look: PixelLook, ink: string): PersonPalette[] {
  return TILE_COLOURS[look].map((tile) => ({ a: tile, b: tile, ink }));
}

export const PIXEL_LIGHT_PALETTE: PackPalette = {
  spaceAccents: SPACE_ACCENTS,
  people: people("pixel-light", "#0d2130"),
};

export const PIXEL_DARK_PALETTE: PackPalette = {
  spaceAccents: SPACE_ACCENTS_DARK,
  people: people("pixel-dark", "#eef4f8"),
};

export function isPixelLook(look: LookId): look is PixelLook {
  return look === "pixel-light" || look === "pixel-dark";
}
