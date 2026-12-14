// Pixel City's sprites (design-system 4.5, 11.5, 11.7; the mockup's
// "Sprites"): the 12 x 12 people rows, the landmark of every kind of the
// landmark library, the home dome, the crane (New) and the door (Join), and
// the clouds. The crane, the door and the clouds are the mockup's, cell for
// cell. The landmarks (and the skyline's other buildings in `buildings.ts`
// and `cityLandmarks.ts`) are one set in one hand: shared material ramps
// (cream, stone, red, brick, steel, amber, glass, water, green; each a
// highlight, base and shade), light from the top left (highlight on the left
// face, shade on the right), a 1-px ink outline (#1b2530) around every solid
// mass so it reads on the day, sea and night bands alike, and thin members
// (masts, cables, legs, sails) drawn as unoutlined two-tone lines. At most 26
// cells a side, drawn at x2.
// Cells whose palette entry is `blink` or `twinkle` are the lit ones the
// skyline blinks in steps (the mockup's `.blink` and `.twk` classes).

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { placeLandmark, type LandmarkKind } from "../../../ui/art/placeModel";
import type { Sprite } from "./pixelArt";

// ---------------------------------------------------------------------------
// People (the mockup's AV_ROWS). H hair, h hair shade, S skin, s skin
// shade, E eyes, M mouth, T top. Glasses, headphones and the cap are
// accessories laid over any style (`renderAvatar`), so the nine styles are
// hair only (the mockup's glasses and cap rows without them, plus a spiky
// crop in the same hand).

export const AVATAR_STYLES = ["short", "crop", "long", "beard", "bob", "curly", "buzz", "bun", "spiky"] as const;
export type AvatarStyle = (typeof AVATAR_STYLES)[number];

export const AVATAR_ROWS: Readonly<Record<AvatarStyle, readonly string[]>> = {
  short: ["............", "...HHHHH....", "..HHHHHHHH..", "..HhHHHHHHH.", "..HSSSSSSHH.", "..SSESSESS..", "..SSSSSSSS..", "...SSMMSS...", "...sSSSSs...", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
  crop: ["............", "...HHHHHH...", "..HHHHHHHH..", "..HHHHHHHH..", "..HSSSSSSH..", "..SSESSESS..", "..SSSSSSSS..", "...SSMMSS...", "...sSSSSs...", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
  long: ["............", "...HHHHHH...", "..HHHHHHHH..", ".HHHHHHHHHH.", ".HHSSSSSSHH.", ".HSSESSESSH.", ".HSSSSSSSSH.", ".HSSSMMSSSH.", ".HHSSSSSSHH.", ".HH.ssss.HH.", ".HTTTTTTTTH.", ".TTTTTTTTTT."],
  beard: ["............", "............", "...HHHHHH...", "..HHHHHHHH..", "..HSSSSSSH..", "..SSESSESS..", "..SSSSSSSS..", "..hSSSSSSh..", "..hhhMMhhh..", "...hhhhhh...", "..TTTTTTTT..", ".TTTTTTTTTT."],
  bob: ["............", "...HHHHHH...", "..HHHHHHHH..", ".HHHHHHHHHH.", ".HHHHHHHHHH.", ".HSSESSESSH.", ".HSSSSSSSSH.", ".HHSSMMSSHH.", ".HH.SSSS.HH.", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
  curly: ["..H.HH.H.H..", ".HHHHHHHHHH.", "HHHHHHHHHHHH", "HHHHHHHHHHHH", "HHHSSSSSSHHH", "HHSSESSESSHH", "HHSSSSSSSSHH", ".HSSSMMSSSH.", ".HHSSSSSSHH.", "..H.ssss.H..", "..TTTTTTTT..", ".TTTTTTTTTT."],
  buzz: ["............", "............", "...HHHHHH...", "..HHHHHHHH..", "..SSSSSSSS..", "..SSESSESS..", "..SSSSSSSS..", "..SSSMMSSS..", "...hSSSSh...", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
  bun: [".....HH.....", "....HHHH....", "...HHHHHH...", "..HHHHHHHH..", "..HSSSSSSH..", "..SSESSESS..", "..SSSSSSSS..", "...SSMMSS...", "...sSSSSs...", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
  spiky: ["..H..H..H...", "..HH.HH.HH..", "..HHHHHHHHH.", "..HhHHHhHHH.", "..HSSSSSSHH.", "..SSESSESS..", "..SSSSSSSS..", "...SSMMSS...", "...sSSSSs...", "....ssss....", "..TTTTTTTT..", ".TTTTTTTTTT."],
};

/** The accessories laid over a style (the mockup's glasses and cap rows; headphones in the same hand). */
export const AVATAR_ACCESSORIES = ["none", "glasses", "headphones", "cap"] as const;
export type AvatarAccessory = (typeof AVATAR_ACCESSORIES)[number];

/** The cells an accessory sets, as `[x, y, char]`: G lens, P gear, C cap (in the top's colour). */
export const ACCESSORY_CELLS: Readonly<Record<Exclude<AvatarAccessory, "none">, ReadonlyArray<readonly [number, number, string]>>> = {
  glasses: [
    [3, 5, "G"],
    [5, 5, "G"],
    [6, 5, "G"],
    [8, 5, "G"],
  ],
  headphones: [
    [3, 0, "P"],
    [4, 0, "P"],
    [5, 0, "P"],
    [6, 0, "P"],
    [7, 0, "P"],
    [8, 0, "P"],
    [2, 1, "P"],
    [9, 1, "P"],
    [1, 2, "P"],
    [10, 2, "P"],
    [1, 3, "P"],
    [10, 3, "P"],
    [1, 4, "P"],
    [10, 4, "P"],
    [0, 5, "P"],
    [1, 5, "P"],
    [10, 5, "P"],
    [11, 5, "P"],
    [0, 6, "P"],
    [1, 6, "P"],
    [10, 6, "P"],
    [11, 6, "P"],
  ],
  cap: [
    [3, 1, "C"],
    [4, 1, "C"],
    [5, 1, "C"],
    [6, 1, "C"],
    [7, 1, "C"],
    [8, 1, "C"],
    [2, 2, "C"],
    [3, 2, "C"],
    [4, 2, "C"],
    [5, 2, "C"],
    [6, 2, "C"],
    [7, 2, "C"],
    [8, 2, "C"],
    [9, 2, "C"],
    [2, 3, "C"],
    [3, 3, "C"],
    [4, 3, "C"],
    [5, 3, "C"],
    [6, 3, "C"],
    [7, 3, "C"],
    [8, 3, "C"],
    [9, 3, "C"],
    [10, 3, "C"],
    [11, 3, "C"],
  ],
};

/** The size of a person sprite, in cells. */
export const AVATAR_CELLS = 12;

// ---------------------------------------------------------------------------
// Landmarks (2 CSS px per cell on the skyline). Lit cells take the palette
// values `BLINK` (the red beacon) and `TWINKLE` (lit windows).

export const BLINK = "blink";
export const TWINKLE = "twinkle";

/** The beacon red and the lit glass the blinking cells show. */
export const LIT = { blink: "#ff5a3c", twinkle: "#8fe0ef", twinkleSoft: "#93c1ea" } as const;

/** A landmark sprite, with the colours its lit cells show (`BLINK`, `TWINKLE`). */
export interface LandmarkSprite extends Sprite {
  lit?: Readonly<Record<string, string>>;
}

const TOKYO: LandmarkSprite = {
  palette: { E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", R: "#d9482b", U: "#ffd66e", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
  lit: { Z: LIT.blink },
  rows: [
    "......Z......", "......I......", "......I......",
    "......a......", "......a......", ".....Ear.....",
    "....kEWrk....", "...kHWWWwk...", "....kUkUk....",
    "...kERRRrk...", "....kkkkk....", ".....EWr.....",
    ".....ERr.....", ".....EWr.....", "...kEkkkrk...",
    "..kHWWWWWwk..", "...kUkUkUk...", "..kERRRRRrk..",
    "...kkkkkkk...", "....ER.Rr....", "...ER...Rr...",
    "...WWWWWWw...", "..Errrrrrrr..", "..ER.....Rr..",
    ".ER.......Rr.", ".kk.......kk.",
  ],
};

const GALATA: LandmarkSprite = {
  palette: { A: "#8e9aa5", F: "#e08a66", H: "#fffdf4", I: "#cfd6dc", T: "#c0603f", U: "#ffd66e", W: "#f7f2e4", a: "#56697a", k: "#1b2530", t: "#8e3f2a", w: "#cfc6b2" },
  rows: [
    "....kIk....", "....kak....", "...kIAak...",
    "...kIAak...", "..kIAAaak..", "..kIAAAak..",
    ".kIAAAAaak.", ".kIAAAAAak.", "kIAAAAAAaak",
    "kHWWWWWWWwk", "kWkWkWkWkwk", "kwwwwwwwwwk",
    "kFTTTTTTttk", "kFTTkTTTttk", "kFTTUTTTttk",
    "kFTTTTTTttk", "kFTTTTTkTtk", "kFTTTTTUttk",
    "kFTTTTTTttk", "kFkTTTTTttk", "kFUTTTTTttk",
    "kFTTTkkTttk", ".kkkk..kkk.",
  ],
};

/** The geodesic dome on its plinth (the mockup's `domeRows`), the vantage point of both artworks. */
function domeRows(): string[] {
  const w = 18;
  const h = 21;
  const cx = 8.5;
  const cy = 8;
  const r = 7.8;
  const rows: string[] = [];
  for (let y = 0; y < h; y += 1) {
    let row = "";
    for (let x = 0; x < w; x += 1) {
      const dx = x - cx;
      const dy = y - cy;
      let char = ".";
      if (y <= 15 && dx * dx + dy * dy <= r * r) {
        const lit = dx * 0.7 + dy * 0.7;
        char = lit > 3.4 ? "w" : lit < -4.6 ? "H" : "W";
        const lattice = (x + y) % 5 === 0 || (x - y + 50) % 5 === 0 || y === 3 || y === 7;
        if (lattice) char = lit > 3.4 ? "L" : "l";
        if (y === 11) char = "R";
        if (y === 12) char = "r";
      }
      if (y >= 14 && y <= 16 && x >= 5 && x <= 12) char = y === 14 ? "P" : "p";
      if (y >= 16 && y <= 18 && ((x >= 1 && x <= 3) || (x >= 14 && x <= 16))) char = y === 16 ? "P" : "p";
      if (y === 17 && x >= 3 && x <= 14) char = "P";
      if (y === 18 && x >= 3 && x <= 14) char = "p";
      if (y === 19) char = "P";
      if (y === 20) char = "p";
      row += char;
    }
    rows.push(row);
  }
  return outlined(rows);
}

/** The building set's 1-px ink outline (`k`): every empty cell beside a filled one, by its four sides. */
function outlined(rows: readonly string[]): string[] {
  const filled = (x: number, y: number) => {
    const char = rows[y]?.[x];
    return char !== undefined && char !== ".";
  };
  return rows.map((row, y) =>
    [...row].map((char, x) => (char === "." && (filled(x - 1, y) || filled(x + 1, y) || filled(x, y - 1) || filled(x, y + 1)) ? "k" : char)).join(""),
  );
}

export const HOME_DOME: LandmarkSprite = {
  palette: { H: "#fffdf4", W: "#f6eedb", w: "#d6cbb1", l: "#c2b89f", L: "#a89d84", R: "#d24a2e", r: "#962c1a", P: "#cfd6dc", p: "#8e9aa5", k: "#1b2530" },
  rows: domeRows(),
};

export const CRANE: LandmarkSprite = {
  palette: { Y: "#f0b429", y: "#c48a12", k: "#1b2530", G: "#8fa3b3" },
  rows: [
    ".........Y......", "YYYYYYYYYYYYYYY.", "k........YyY..G.", "k........YyY..G.", "k........YYY....", "kk.......YyY....", "kk.......YyY....",
    ".........YYY....", ".........YyY....", ".........YyY....", ".........YYY....", ".........YyY....", ".........YyY....", "........yYYYy...",
  ],
};

export const DOOR: LandmarkSprite = {
  palette: { S: "#e6ddc6", s: "#b3a88f", B: "#5c9bd6", b: TWINKLE, W: "#fff5d8" },
  lit: { b: LIT.twinkleSoft },
  rows: [
    "....SSSS....", "..SSssssSS..", ".SsBBBBBBsS.", ".SsBbBBbBsS.", "SsBBBWWBBBsS", "SsBBWWWWBBsS", "SsBbBBBBbBsS", "SsBBBbBBBBsS",
    "SsBBBBBbBBsS", "SsbBBBBBBbsS", "SsBBbBBBBBsS", "SsBBBBBbBBsS", "SSSSSSSSSSSS",
  ],
};

/** A scaffold: a Space this device is still fetching, whose place is not known yet. */
export const SCAFFOLD: LandmarkSprite = {
  palette: { A: "#8e9aa5", a: "#56697a", Y: "#f0b429" },
  rows: [
    "a.........a", "aAAAAAAAAAa", "a..A...A..a", "a.A...A...a", "aAAAAAAAAAa", "a...A...A.a", "a..A...A..a",
    "aAAAAAAAAAa", "a.A...A...a", "a...A...A.a", "aYAYAYAYAYa", "a.........a",
  ],
};

const CLOCK_TOWER: LandmarkSprite = {
  palette: { F: "#e08a66", H: "#fffdf4", S: "#e6ddc6", T: "#c0603f", U: "#ffd66e", W: "#f7f2e4", a: "#56697a", k: "#1b2530", s: "#b3a88f", t: "#8e3f2a" },
  rows: [
    "...kak...", "...kak...", "..kFTtk..",
    ".kFTTTtk.", "kFTTTTttk", "kWSSSSSsk",
    "kWSHHHSsk", "kWHHkHHsk", "kWHHkkHsk",
    "kWSHHHSsk", "kWSSSSSsk", "kWSUSUSsk",
    "kWSUSUSsk", "kWSSSSSsk", "kWSUSUSsk",
    "kWSUSUSsk", "kWSSSSSsk", "kWSSSSSsk",
    "kWSSkSSsk", "kWSSkSSsk", ".kkk.kkk.",
  ],
};

const LIGHTHOUSE: LandmarkSprite = {
  palette: { A: "#8e9aa5", E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", R: "#d9482b", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
  lit: { Z: LIT.blink },
  rows: [
    "...kak...", "..kErrk..", ".kERRRrk.",
    "..kZZZk..", ".kkZZZkk.", "kIAAAAAak",
    ".kkHWwkk.", "..kERrk..", "..kERrk..",
    "..kHWwk..", ".kHWWWwk.", ".kERRRrk.",
    ".kERRRrk.", ".kHWkWwk.", ".kHWWWwk.",
    "kERRRRRrk", "kERRRRRrk", "kHWWkWWwk",
    "kHWWkWWwk", ".kkk.kkk.",
  ],
};

const RADIO_MAST: LandmarkSprite = {
  palette: { A: "#8e9aa5", E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", R: "#d9482b", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
  lit: { Z: LIT.blink },
  rows: [
    "....Z....", "....I....", "....a....",
    "...ERr...", "...E.r...", "...Ear...",
    "...HWw...", "...AaA...", "..HA.Aw..",
    "..ARRRA..", "..Aa..A..", "..A..aA..",
    "..AWWWA..", ".Aa....A.", ".A....aA.",
    ".ARRRRRA.", ".Aa....A.", "AE....arA",
    "AWWWWWWWA", "kIAAAAAak", ".kkkkkkk.",
  ],
};

const SUSPENSION_BRIDGE: LandmarkSprite = {
  palette: { A: "#8e9aa5", E: "#e8704f", I: "#cfd6dc", R: "#d9482b", a: "#56697a", k: "#1b2530", r: "#9b2d1a" },
  rows: [
    "...kErk............kErk...", "...kErk............kErk...", "...kRRR............RRRk...",
    "...RErAR..........RkErR...", "..RAErA.R........RAkErkR..", "...ARRA..R......R.AkRRk...",
    ".R.AErA..ARRRRRR..AkErk.R.", "R..kErk..A..A..A..AkErk.AR", "IIIIErIIIIIIIIIIIIIIErIIII",
    "aaaaEraaaaaaaaaaaaaaEraaaa", "kkkkErkkkkkkkkkkkkkkErkkkk", "...kErk............kErk...",
  ],
};

const FERRIS_WHEEL: LandmarkSprite = {
  palette: { A: "#8e9aa5", C: TWINKLE, H: "#fffdf4", I: "#cfd6dc", R: "#d9482b", W: "#f7f2e4", Y: "#f0b429", a: "#56697a", k: "#1b2530", w: "#cfc6b2" },
  lit: { C: LIT.twinkle },
  rows: [
    "......kkkkk......", "....kYHHHWWRk....", "...kHHHkwkWWWk...",
    "..kHHkk.w.kkWWk..", "..CHkw..w..wkWC..", ".kHHk.w.w.w.kWWk.",
    ".kHk...www...kWk.", ".kHwwwwwIwwwwwWk.", ".kWk...waw....w..",
    ".kWWk.wAwaw..ww..", "..RWkw.Awa.w.wR..", "..kWWkA.w.a.ww...",
    "...kWWAkw.aww....", "....kAWWWwwa.....", ".....aaaaaaa.....",
    "..kkAkkkkkkkakk..", ".kIAAAAAAAAAAAak.", "..kkkkkkkkkkkkk..",
  ],
};

const WIND_TURBINES: LandmarkSprite = {
  palette: { A: "#8e9aa5", H: "#fffdf4", J: "#3f5a6d", W: "#f7f2e4", X: "#8fae62", a: "#56697a", k: "#1b2530", x: "#6b8b4d" },
  rows: [
    "..................", "..................", ".....H............",
    "....HA............", "....HA............", "...HaJ.......H....",
    ".HHAAH.......HA...", ".AA.WAH.....HaJ...", "....WAAH...HAAH...",
    "....WA.A...A.WAH..", "....WA.......WAA..", "....WA.......WA...",
    "....WA.......WA...", "....WA.......WA...", ".kkkWAkkkkkkkWAkk.",
    "kXXXXXxxxxxxxxxxxk", ".kkkkkkkkkkkkkkkk.",
  ],
};

const KILN: LandmarkSprite = {
  palette: { A: "#8e9aa5", F: "#e08a66", I: "#cfd6dc", T: "#c0603f", U: "#ffd66e", k: "#1b2530", t: "#8e3f2a" },
  rows: [
    "....II......", "...IIAI.....", ".....IA.....",
    "....kFTk....", "...kFTTtk...", "...kFTTtk...",
    "..kFTTTTtk..", ".kFTTTTTTtk.", "kFTTTTTTTttk",
    "kFTTTTTTTttk", "kFTTkkkTTttk", "kFTTkUUkTttk",
    "kttttttttttk", ".kkkkkkkkkk.",
  ],
};

/** Every landmark of the library, as Pixel City draws it. */
export const LANDMARK_SPRITES: Readonly<Record<LandmarkKind, LandmarkSprite>> = {
  "lattice-tower": TOKYO,
  "round-tower": GALATA,
  "clock-tower": CLOCK_TOWER,
  lighthouse: LIGHTHOUSE,
  "radio-mast": RADIO_MAST,
  "suspension-bridge": SUSPENSION_BRIDGE,
  "ferris-wheel": FERRIS_WHEEL,
  observatory: HOME_DOME,
  "wind-turbines": WIND_TURBINES,
  kiln: KILN,
};

/**
 * A place's landmark sprite: the sprite of the landmark its key draws
 * (`placeLandmark`).
 */
export function landmarkSprite(place: PlaceRef): LandmarkSprite {
  return LANDMARK_SPRITES[placeLandmark(place)];
}

// ---------------------------------------------------------------------------
// Clouds (the mockup's CLOUDS and CLOUD_PAL).

export const CLOUD_ROWS = {
  a: ["......HHHH..........", "....HHHHHHH.HHH.....", "..HHHCCCCHHHHHHH....", ".HHCCCCCCCCCCCCHHH..", "HCCCCCCCCCCCCCCCCCH.", "CCCCCCCCCCCCCCCCCCCC", ".SSSCCCCSSSSCCCSSSS.", "...SSSSSSS..SSSSS..."],
  b: ["....HHH......", "..HHHHHHHH...", ".HCCCCCCCHHH.", "CCCCCCCCCCCCC", ".SSCCCCCSSSS.", "...SSSSS....."],
  c: ["..........HHHHH.............", "......HHHHHHHHHHH..HHHH.....", "....HHHHCCCCCCHHHHHHHHHHH...", "..HHHCCCCCCCCCCCCCCCCCHHHH..", ".HCCCCCCCCCCCCCCCCCCCCCCCHH.", "HCCCCCCCCCCCCCCCCCCCCCCCCCCH", "CCCCCCCCCCCCCCCCCCCCCCCCCCCC", ".SSSSCCCCCSSSSSSCCCCCSSSSSS.", "....SSSSSSS...SSSSSSSSS....."],
} as const;
export type CloudKind = keyof typeof CLOUD_ROWS;
