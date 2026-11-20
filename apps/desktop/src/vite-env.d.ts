/// <reference types="vite/client" />

/** The build-time GIPHY key (vite.config.ts define). */
declare const __GIPHY_KEY__: string;

/** The hexcodes the build generated an emoji drawing file for (scripts/build-emoji-graphics.mjs). */
declare module "virtual:emoji-graphics" {
  export const EMOJI_GRAPHIC_HEXES: readonly string[];
}
