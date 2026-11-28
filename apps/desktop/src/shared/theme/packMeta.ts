// The small, eager part of a pack manifest (design-system 2.6): the ids it
// declares, the scheme each look was designed in, and the faces its roles use.
// It is separate from the pack's heavy index so the look tables, the boot
// script's list and the Vite config can read it without loading React kits.

import type { OrbitFamily } from "./orbitStyle";

/** A look is one experience in one scheme (design-system 2.2). */
export type Scheme = "light" | "dark";

export interface PackLook<L extends string = string> {
  id: L;
  scheme: Scheme;
  /** The scheme the experience was designed in; the other look is derived. */
  native: boolean;
}

/** What a pack declares eagerly, before its palettes and kits. */
export interface ThemePackMeta<L extends string = string, Id extends string = string> {
  id: Id;
  looks: readonly PackLook<L>[];
  /** The Devices orbit family this pack's looks draw. */
  orbit: OrbitFamily;
  /** The faces the display, label, brand and mono roles use (design-system 3.6). */
  fonts: readonly string[];
}

/** The local face every illustrated look shares; Segoe UI never swaps. */
export const BAHNSCHRIFT = '600 16px "Hub Bahnschrift"';
