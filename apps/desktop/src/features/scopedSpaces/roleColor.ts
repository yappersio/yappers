// Role colours (test round 1, T10): the palette the role form offers, how a hex
// text becomes a colour, and how a colour is made readable in a look. Pure: no
// React, store or bridge calls.
//
// A role colour is the owner's choice and is stored as it was chosen. Names are
// drawn on the looks' own surfaces, though, and no single colour reads on both
// a light and a dark one, so `readableRoleColor` moves a colour's lightness
// just far enough for it to reach `ROLE_TEXT_CONTRAST` on every surface a name
// is drawn on in that look (hue and saturation stay). The swatches and the
// stored value keep the chosen colour.

import { normalizeHex } from "../../shared/format/color";
import { SCOPED_ROLE_COLOR_MAX } from "../../bridge/scopedRolesBridge";
import { contrastRatio, parseColor, type Rgba } from "../../shared/theme/contrastPairs";
import type { LookId } from "../../shared/theme/experiences";
import type { ThemeFile } from "../../shared/theme/themeData";
import { isThemeOnLook } from "../../shared/theme/themePaints";

/** One colour of the role form's palette. `id` names it in the catalog (`roleLooks.colorName`). */
export interface RoleColorSwatch {
  readonly id: string;
  readonly color: number;
}

/**
 * The palette, in display order: a vivid row that suits the dark looks, then
 * the same hues deeper for the light ones. Any of them can still be chosen in
 * any look; `readableRoleColor` shows it readable there.
 */
export const ROLE_COLOR_PALETTE: readonly RoleColorSwatch[] = [
  { id: "teal", color: 0x1abc9c },
  { id: "green", color: 0x2ecc71 },
  { id: "blue", color: 0x3498db },
  { id: "purple", color: 0x9b59b6 },
  { id: "pink", color: 0xe91e63 },
  { id: "yellow", color: 0xf1c40f },
  { id: "orange", color: 0xe67e22 },
  { id: "red", color: 0xe74c3c },
  { id: "deepTeal", color: 0x11806a },
  { id: "deepGreen", color: 0x1f8b4c },
  { id: "deepBlue", color: 0x206694 },
  { id: "deepPurple", color: 0x71368a },
  { id: "deepPink", color: 0xad1457 },
  { id: "gold", color: 0xc27c0e },
  { id: "deepOrange", color: 0xa84300 },
  { id: "deepRed", color: 0x992d22 },
];

/** `color` as a CSS hex colour: `#3498db`. */
export function roleColorCss(color: number): string {
  return `#${color.toString(16).padStart(6, "0")}`;
}

/** `color` as the custom colour field shows it: `#3498DB`. */
export function roleColorText(color: number): string {
  return roleColorCss(color).toUpperCase();
}

/**
 * The colour a hex text names: `#RRGGBB` or `#RGB`, the hash optional, any
 * case, surrounding whitespace ignored; `null` for anything else.
 */
export function parseRoleColorText(text: string): number | null {
  const hex = normalizeHex(text);
  return hex === null ? null : Number.parseInt(hex.slice(1), 16);
}

/** What the custom colour field holds: nothing (no colour), a colour, or text that is neither. */
export type RoleColorDraft =
  | { kind: "none" }
  | { kind: "color"; color: number }
  | { kind: "invalid" };

/** Reads the custom colour field's text; a bare hash counts as empty, for it is how a colour starts. */
export function readRoleColorDraft(text: string): RoleColorDraft {
  const trimmed = text.trim();
  if (trimmed === "" || trimmed === "#") return { kind: "none" };
  const color = parseRoleColorText(trimmed);
  return color === null ? { kind: "invalid" } : { kind: "color", color };
}

// ---------------------------------------------------------------------------
// Readability.

/**
 * The contrast a role colour aims for against every surface its name is
 * drawn on: WCAG AA for reading text (4.5) and a margin for the hover and
 * selected fills laid over those surfaces.
 */
export const ROLE_TEXT_CONTRAST = 4.7;

/**
 * The four opaque surfaces a name is drawn on, in the order reading, aside,
 * nav and overlay, from each look's token file. A theme's own `-solid`
 * overrides replace the entries it sets (`roleSurfacesForTheme`).
 * `roleColor.test.ts` keeps this table and the files in step.
 */
export const ROLE_TEXT_SURFACES: Readonly<Record<LookId, readonly string[]>> = {
  "sky-light": ["#f0f3ef", "#e8eeeb", "#e8eeeb", "#f0f3ef"],
  "sky-dark": ["#1b293c", "#213044", "#213044", "#243449"],
  "night-dark": ["#070b16", "#080c19", "#080c19", "#111a2e"],
  "lens-light": ["#ffffff", "#ffffff", "#efeeea", "#ffffff"],
  "lens-dark": ["#1a1b1e", "#1a1b1e", "#121315", "#222327"],
  "horizon-dark": ["#0d1830", "#101c36", "#101c36", "#16223c"],
  "pixel-light": ["#fffdf8", "#edf4fa", "#edf4fa", "#ffffff"],
  "pixel-dark": ["#0e1d2b", "#0f2233", "#0f2233", "#15293b"],
  "relay-dark": ["#0c0d0b", "#111310", "#111310", "#181b16"],
  "terminal-dark": ["#000000", "#000000", "#000000", "#000000"],
};

const ROLE_TEXT_SURFACE_TOKENS = [
  "--hub-surface-reading-solid",
  "--hub-surface-aside-solid",
  "--hub-surface-nav-solid",
  "--hub-surface-overlay-solid",
] as const;

/**
 * The surfaces a name is drawn on with `theme` on `look`, or undefined when
 * the theme is not on this look (the base table then applies). A theme value
 * that is a `var()` is left to the base table: role colours only need an
 * opaque colour here.
 */
export function roleSurfacesForTheme(
  look: LookId,
  theme: Pick<ThemeFile, "base" | "scheme" | "colours">,
): readonly string[] | undefined {
  if (!isThemeOnLook(theme, look)) return undefined;
  return ROLE_TEXT_SURFACE_TOKENS.map((token, index) => {
    const value = theme.colours[token];
    const fallback = ROLE_TEXT_SURFACES[look][index];
    if (value === undefined || value.includes("var(")) return fallback;
    try {
      return parseColor(value) === null ? fallback : value;
    } catch {
      return fallback;
    }
  });
}

interface Rgb {
  r: number;
  g: number;
  b: number;
}

const WHITE: Rgb = { r: 255, g: 255, b: 255 };
const BLACK: Rgb = { r: 0, g: 0, b: 0 };

function rgbOf(color: number): Rgb {
  return { r: (color >> 16) & 255, g: (color >> 8) & 255, b: color & 255 };
}

function colorOf({ r, g, b }: Rgb): number {
  return (r << 16) | (g << 8) | b;
}

function solid({ r, g, b }: Rgb): Rgba {
  return { r, g, b, a: 1 };
}

function rgbToHsl({ r, g, b }: Rgb): { h: number; s: number; l: number } {
  const red = r / 255;
  const green = g / 255;
  const blue = b / 255;
  const max = Math.max(red, green, blue);
  const min = Math.min(red, green, blue);
  const l = (max + min) / 2;
  if (max === min) return { h: 0, s: 0, l };
  const delta = max - min;
  const s = l > 0.5 ? delta / (2 - max - min) : delta / (max + min);
  let h: number;
  if (max === red) h = (green - blue) / delta + (green < blue ? 6 : 0);
  else if (max === green) h = (blue - red) / delta + 2;
  else h = (red - green) / delta + 4;
  return { h: h * 60, s, l };
}

function hslToRgb(h: number, s: number, l: number): Rgb {
  const chroma = (1 - Math.abs(2 * l - 1)) * s;
  const sector = (h % 360) / 60;
  const x = chroma * (1 - Math.abs((sector % 2) - 1));
  const [r1, g1, b1] =
    sector < 1
      ? [chroma, x, 0]
      : sector < 2
        ? [x, chroma, 0]
        : sector < 3
          ? [0, chroma, x]
          : sector < 4
            ? [0, x, chroma]
            : sector < 5
              ? [x, 0, chroma]
              : [chroma, 0, x];
  const m = l - chroma / 2;
  return {
    r: Math.round((r1 + m) * 255),
    g: Math.round((g1 + m) * 255),
    b: Math.round((b1 + m) * 255),
  };
}

/** The lowest contrast `rgb` reaches on any of `surfaces`. */
function worstContrast(rgb: Rgb, surfaces: readonly Rgba[]): number {
  const text = solid(rgb);
  return Math.min(...surfaces.map((surface) => contrastRatio(text, surface)));
}

function surfacesOf(look: LookId, surfaces = ROLE_TEXT_SURFACES[look]): Rgba[] {
  return surfaces.map((value) => {
    const surface = parseColor(value);
    if (surface === null) throw new Error(`role text surface ${value} is not a colour`);
    return surface;
  });
}

/**
 * `rgb` with its lightness moved toward white or black, whichever the
 * surfaces call for, by the least amount that reaches `ROLE_TEXT_CONTRAST`
 * on all of them; hue and saturation stay. A colour that already reads is
 * returned as it is. Contrast only grows toward the extreme, so a binary
 * search finds the smallest move; a rounding step that lands just short is
 * pushed on until it does not.
 */
function nudge(rgb: Rgb, surfaces: readonly Rgba[]): Rgb {
  if (worstContrast(rgb, surfaces) >= ROLE_TEXT_CONTRAST) return rgb;
  const towardWhite = worstContrast(WHITE, surfaces) >= worstContrast(BLACK, surfaces);
  const { h, s, l } = rgbToHsl(rgb);
  const extreme = towardWhite ? 1 : 0;
  let reads = extreme;
  let falls = l;
  for (let step = 0; step < 24; step += 1) {
    const middle = (reads + falls) / 2;
    if (worstContrast(hslToRgb(h, s, middle), surfaces) >= ROLE_TEXT_CONTRAST) reads = middle;
    else falls = middle;
  }
  let result = hslToRgb(h, s, reads);
  for (let step = 1; step <= 50 && worstContrast(result, surfaces) < ROLE_TEXT_CONTRAST; step += 1) {
    result = hslToRgb(h, s, reads + (extreme - reads) * (step / 50));
  }
  return result;
}

/** Bounded, for a role list is short; the cache only spares the search for every message. */
const readable = new Map<string, string>();
const READABLE_CACHE_MAX = 512;

/**
 * The CSS colour to draw a name in when its role is coloured `color`, in
 * `look`: the colour itself where it reads on that look's surfaces, else its
 * lightness moved until it does (`ROLE_TEXT_CONTRAST`).
 */
export function readableRoleColor(
  color: number, look: LookId, backgrounds?: readonly string[],
): string {
  const key = `${look}:${color}:${backgrounds?.join() ?? ""}`;
  const cached = readable.get(key);
  if (cached !== undefined) return cached;
  const bounded = Math.min(Math.max(Math.trunc(color), 0), SCOPED_ROLE_COLOR_MAX);
  const css = roleColorCss(colorOf(nudge(rgbOf(bounded), surfacesOf(look, backgrounds))));
  if (readable.size >= READABLE_CACHE_MAX) readable.clear();
  readable.set(key, css);
  return css;
}
