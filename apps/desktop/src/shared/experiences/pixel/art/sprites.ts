// Pixel City's sprites (design-system 4.5, 11.5, 11.7; the mockup's
// "Sprites"): the 12 x 12 people rows, the landmark of every kind of the
// landmark library, the home dome, the crane (New) and the door (Join), and
// the clouds. The mockup's own sprites are copied cell for cell (Tokyo's
// tower, Galata, the dome, the crane, the door, the clouds); the kinds the
// mockup does not draw are drawn in the same hand, palette and scale (at
// most 26 cells a side, drawn at x2).
// Cells whose palette entry is `blink` or `twinkle` are the lit ones the
// skyline blinks in steps (the mockup's `.blink` and `.twk` classes).

import type { LandmarkKind } from "../../../ui/art/landmarks";
import type { PlaceModel } from "../../../theme/themePack";
import type { Sprite, SpritePalette } from "./pixelArt";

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
  palette: { R: "#d9482b", r: "#9b2d1a", W: "#f7f2e4", w: "#cfc6b2", Y: "#ffd66e" },
  rows: [
    "......r......", "......R......", "......W......", "......R......", ".....rRR.....", ".....WWW.....", ".....rRR.....",
    "....YYYYY....", "....wWWWW....", ".....rRR.....", ".....rRR.....", ".....wWW.....", ".....rRR.....", "....rRRRR....",
    "...wWWWWWW...", "...YYYYYYY...", "...wWWWWWW...", "...rR...rR...", "...rR...RR...", "..rRwWWWwRR..", "..rR.....RR..",
    "..r.......R..", ".rRRRRRRRRRR.", ".r.........R.", "rR.........RR", "r...........R",
  ],
};

const GALATA: LandmarkSprite = {
  palette: { k: "#1b2530", S: "#4d5d6b", s: "#8aa0b1", C: "#f3e6c4", T: "#c0603f", t: "#8e3f2a", Y: "#ffd98a" },
  rows: [
    ".....k.....", ".....S.....", "....sSS....", "....sSS....", "...ssSSS...", "...ssSSS...", "..sssSSSS..", "..sssSSSS..",
    ".sssSSSSSS.", "CCCCCCCCCCC", ".CkCkCkCkC.", ".CkCkCkCkC.", "CCCCCCCCCCC", ".tTTTTTTTt.", ".tTTYTTTTt.", ".tTTTTTTTt.",
    ".tTTTTTYTt.", ".tTTTTTTTt.", ".tTYTTTTTt.", ".tTTTTTTTt.", ".tTTTTTTTt.", "ttTTTTTTTtt", "ttTTTTTTTtt",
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
  return rows;
}

export const HOME_DOME: LandmarkSprite = {
  palette: { H: "#fffdf4", W: "#f6eedb", w: "#d6cbb1", l: "#c2b89f", L: "#a89d84", R: "#d24a2e", r: "#962c1a", P: "#cfd6dc", p: "#8e9aa5" },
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

/** A mosque's dome between two minarets (the landmark library's `dome-minarets`). */
const DOME_MINARETS: LandmarkSprite = {
  palette: { W: "#f7f2e4", w: "#cfc6b2", T: "#c0603f", t: "#8e3f2a", k: "#1b2530", Y: "#ffd98a" },
  rows: [
    "..k.............k..", "..t.............t..", "..T......k......T..", "..W......t......W..", "..w.....TTT.....w..",
    "..W...TTTTTTT...W..", "..W..TTTTTTTTT..W..", "..W.tTTTTTTTTTt.W..", "..w.ttttttttttt.w..", "..W.WWWWWWWWWWW.W..",
    ".tTtwWWkWWWkWWwtTt.", ".WWWWWWkWWWkWWWWWW.", ".WWYWWWWWWWWWWWYWW.", ".WWYWWkkWWWkkWWYWW.", "wwwwwwkkwwwkkwwwwww",
    "wwwwwwwwwwwwwwwwwww",
  ],
};

const CLOCK_TOWER: LandmarkSprite = {
  palette: { W: "#f3e6c4", w: "#cdb382", T: "#c0603f", t: "#8e3f2a", C: "#fffcf2", k: "#1b2530", Y: "#ffd66e" },
  rows: [
    "....k....", "....t....", "...tTt...", "..tTTTt..", ".tTTTTTt.", ".wWWWWWw.", ".wWCCCWw.", ".wCCkCCw.", ".wCCkkCw.",
    ".wWCCCWw.", ".wWWWWWw.", ".wWYWYWw.", ".wWWWWWw.", ".wWYWYWw.", ".wWWWWWw.", ".wWYWYWw.", ".wWWWWWw.", ".wWYWYWw.",
    ".wWWWWWw.", "wwWWkWWww", "wwWWkWWww",
  ],
};

const LIGHTHOUSE: LandmarkSprite = {
  palette: { W: "#f7f2e4", w: "#cfc6b2", R: "#d9482b", r: "#9b2d1a", k: "#1b2530", L: BLINK, G: "#56697a" },
  lit: { L: "#ffd66e" },
  rows: [
    "....k....", "...rRr...", "..kkkkk..", "..kLLLk..", "..kLLLk..", ".GGGGGGG.", "...rRr...", "...WWw...", "...RRr...",
    "...RRr...", "..WWWWw..", "..WWWWw..", "..RRRRr..", "..RRRRr..", "..WWWWw..", "..WWWWw..", ".RRRRRRr.", ".RRRRRRr.",
    ".WWWkWWw.", "wwwwwwwww",
  ],
};

const RADIO_MAST: LandmarkSprite = {
  palette: { R: BLINK, W: "#f7f2e4", r: "#c8442b", A: "#56697a", a: "#8e9aa5" },
  lit: { R: LIT.blink },
  rows: [
    "....R....", "....A....", "....A....", "...rAr...", "....A....", "...aAa...", "...AaA...", "...rAr...", "...AaA...",
    "...aAa...", "..aA.Aa..", "..rA.Ar..", "..Aa.aA..", "..aA.Aa..", "..A...A..", ".rA...Ar.", ".Aa...aA.", ".aA...Aa.",
    ".A.....A.", "rA.....Ar", "A.......A",
  ],
};

const PAGODA: LandmarkSprite = {
  palette: { R: "#c8442b", r: "#8e3020", W: "#f3e6c4", w: "#cdb382", k: "#1b2530", Y: "#ffd66e", G: "#2b6285" },
  rows: [
    ".......k.......", ".......k.......", "......GGG......", "....GGGGGGG....", "..rGGGGGGGGGr..", "....WRWRWRW....",
    "....wRYRYRw....", "...GGGGGGGGG...", ".rGGGGGGGGGGGr.", "...WRWRWRWRW...", "...wRYRWRYRw...", "..GGGGGGGGGGG..",
    "rGGGGGGGGGGGGGr", "..WRWRWRWRWRW..", "..wRYRWkWRYRw..", "..wRRRWkWRRRw..", "wwwwwwwwwwwwwww",
  ],
};

const SUSPENSION_BRIDGE: LandmarkSprite = {
  palette: { R: "#c8442b", r: "#8e3020", C: "#9b2d1a", D: "#56697a", d: "#1b2530" },
  rows: [
    "....RR..............RR....", "....Rr..............Rr....", "...CRrC............CRrC...", "..C.Rr.C..........C.Rr.C..",
    ".C..RRR.C........C.RRR..C.", "C...Rr...CC....CC...Rr...C", "....Rr.....CCCC.....Rr....", "C.C.RRC.C.C.C.C.C.CRRC.C.C",
    "DDDDRrDDDDDDDDDDDDDDRrDDDD", "ddddRrddddddddddddddRrdddd", "....RR..............RR....", "....Rr..............Rr....",
  ],
};

const FERRIS_WHEEL: LandmarkSprite = {
  palette: { W: "#f7f2e4", w: "#cfc6b2", R: "#d9482b", Y: "#ffd66e", A: "#56697a", C: TWINKLE },
  lit: { C: LIT.twinkle },
  rows: [
    "......RwWR.......", "....ww.W..ww.....", "...Y...W...Y.....", "..w....W....w....", ".w.....W.....w...", ".w..w..W..w..w...",
    "C....w.W.w....C..", "w.....wWw.....w..", "wWWWWWWAWWWWWWw..", "w.....wWw.....w..", "C....w.W.w....C..", ".w..w..W..w..w...",
    ".w....AWA....w...", "..w..A.W.A..w....", "...Y.A...A.Y.....", "....wA...Aw......", "....A.....A......", "AAAAAAAAAAAAAAA..",
  ],
};

const WIND_TURBINES: LandmarkSprite = {
  palette: { W: "#f7f2e4", w: "#cfc6b2", A: "#8e9aa5" },
  rows: [
    "...W..............", "...W........W.....", "...W........W.....", "...Ww.......W.....", "...w.WW.....Ww....",
    "..W..........w.WW.", ".W..w......W......", "W...w.....W..w....", "....w.........w...", "....w.........w...",
    "....w.........w...", "....w.........w...", "....w.........w...", "....w.........w...", "....w.........w...",
    "...www.......www..", "AAAAAAAAAAAAAAAAAA",
  ],
};

const TORII: LandmarkSprite = {
  palette: { R: "#d9482b", r: "#9b2d1a", k: "#1b2530" },
  rows: [
    "kkkkkkkkkkkkkkk", ".RRRRRRRRRRRRR.", "...rR.....Rr...", "..RRRRRRRRRRR..", "...rR..R..Rr...", "...rR.....Rr...",
    "...rR.....Rr...", "...rR.....Rr...", "...rR.....Rr...", "...rR.....Rr...", "..kkkk...kkkk..",
  ],
};

const KILN: LandmarkSprite = {
  palette: { B: "#bf5f3f", b: "#8e3f2a", s: "#cfd6dc", S: "#e4ecf2", k: "#1b2530", Y: "#ffd66e" },
  rows: [
    "....sS......", "...SsS......", "....sSs.....", ".....bB.....", "....bBBb....", "....bBBb....", "...bBBBBb...",
    "..bBBBBBBb..", ".bBBBBBBBBb.", "bBBBBBBBBBBb", "bBBBBBBBBBBb", "bBBBkYYkBBBb", "bBBBkYYkBBBb", "bbbbbbbbbbbb",
  ],
};

/** Every landmark of the library, as Pixel City draws it. */
export const LANDMARK_SPRITES: Readonly<Record<LandmarkKind, LandmarkSprite>> = {
  "lattice-tower": TOKYO,
  "dome-minarets": DOME_MINARETS,
  "round-tower": GALATA,
  "clock-tower": CLOCK_TOWER,
  lighthouse: LIGHTHOUSE,
  "radio-mast": RADIO_MAST,
  pagoda: PAGODA,
  "suspension-bridge": SUSPENSION_BRIDGE,
  "ferris-wheel": FERRIS_WHEEL,
  observatory: HOME_DOME,
  "wind-turbines": WIND_TURBINES,
  torii: TORII,
  kiln: KILN,
};

/**
 * A place's landmark sprite: its model's landmark, except Istanbul, whose
 * pixel landmark is the Galata tower of both artworks (the mockup's `galata`).
 */
export function landmarkSprite(model: PlaceModel): LandmarkSprite {
  if (model.artwork?.id === "istanbul") return GALATA;
  return LANDMARK_SPRITES[model.landmark.kind];
}

/** A sprite's palette with its lit cells shown in their lit colours (for pictures that never blink). */
export function litPalette(sprite: LandmarkSprite): SpritePalette {
  if (sprite.lit === undefined) return sprite.palette;
  return { ...sprite.palette, ...sprite.lit };
}

// ---------------------------------------------------------------------------
// Clouds (the mockup's CLOUDS and CLOUD_PAL).

export const CLOUD_ROWS = {
  a: ["......HHHH..........", "....HHHHHHH.HHH.....", "..HHHCCCCHHHHHHH....", ".HHCCCCCCCCCCCCHHH..", "HCCCCCCCCCCCCCCCCCH.", "CCCCCCCCCCCCCCCCCCCC", ".SSSCCCCSSSSCCCSSSS.", "...SSSSSSS..SSSSS..."],
  b: ["....HHH......", "..HHHHHHHH...", ".HCCCCCCCHHH.", "CCCCCCCCCCCCC", ".SSCCCCCSSSS.", "...SSSSS....."],
  c: ["..........HHHHH.............", "......HHHHHHHHHHH..HHHH.....", "....HHHHCCCCCCHHHHHHHHHHH...", "..HHHCCCCCCCCCCCCCCCCCHHHH..", ".HCCCCCCCCCCCCCCCCCCCCCCCHH.", "HCCCCCCCCCCCCCCCCCCCCCCCCCCH", "CCCCCCCCCCCCCCCCCCCCCCCCCCCC", ".SSSSCCCCCSSSSSSCCCCCSSSSSS.", "....SSSSSSS...SSSSSSSSS....."],
} as const;
export type CloudKind = keyof typeof CLOUD_ROWS;
