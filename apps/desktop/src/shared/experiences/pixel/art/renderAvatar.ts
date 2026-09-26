// Pixel City's avatar (design-system 11.7, owner decision D18; the mockup's
// `avatar()`): a 12 x 12 person sprite composed, from the account id, of
// non-identity traits only -- hair style (9) and a fantasy hair colour (6),
// the head's shape (3), the eyes (3), an accessory (none, glasses,
// headphones, a cap), the top (8) and the background tile (8) -- with the
// look's one skin tone. It is drawn edge to edge in its 12 x 12 cells on the
// tile, notched by one cell at each corner (the mockup's `.av` clip), as a
// vector picture: the box it is shown in decides the cell (36 px: 3 px
// cells), so a box of a multiple of 12 device pixels keeps every cell whole
// (the skins' avatar sizes; the key's integer scale separates the pixel
// ratios). The initials are not drawn: the sprite is the picture.

import type { LookId } from "../../../theme/experiences";
import { subRandom } from "../../../ui/art/seed";
import { HAIR_COLOURS, SPRITE_SKIN, TILE_COLOURS, TOP_COLOURS, isPixelLook, type PixelLook } from "../palettes";
import { spriteRects, type SpritePalette } from "./pixelArt";
import { ACCESSORY_CELLS, AVATAR_ACCESSORIES, AVATAR_CELLS, AVATAR_ROWS, AVATAR_STYLES } from "./sprites";

const HEAD_SHAPES = 3;
const EYE_KINDS = 3;

function pick<T>(random: () => number, items: readonly T[]): T {
  return items[Math.floor(random() * items.length) % items.length];
}

/** Sets cell (x, y) of `rows` to `char` when the cell holds one of `over`. */
function paint(rows: string[][], x: number, y: number, char: string, over: string): void {
  const row = rows[y];
  if (row === undefined || x < 0 || x >= row.length) return;
  if (over.includes(row[x])) row[x] = char;
}

/** The sprite's rows for a seed, and its palette in `look`. */
export function avatarSprite(seed: string, look: PixelLook): { rows: string[]; palette: SpritePalette } {
  const random = subRandom(seed, "pixel-avatar");
  const style = pick(random, AVATAR_STYLES);
  const hair = pick(random, HAIR_COLOURS);
  const head = Math.floor(random() * HEAD_SHAPES);
  const eyes = Math.floor(random() * EYE_KINDS);
  const accessory = pick(random, AVATAR_ACCESSORIES);
  const top = pick(random, TOP_COLOURS);
  const cap = pick(random, TOP_COLOURS.filter((colour) => colour !== top));
  const tile = pick(random, TILE_COLOURS[look]);
  const rows = AVATAR_ROWS[style].map((row) => [...row]);

  // The head: the style's own, a narrower chin, or a wider jaw.
  if (head === 1) {
    paint(rows, 3, 8, ".", "s");
    paint(rows, 8, 8, ".", "s");
  } else if (head === 2) {
    paint(rows, 3, 9, "s", ".");
    paint(rows, 8, 9, "s", ".");
  }
  // The eyes: dots, dots under brows, or lowered, smiling ones.
  if (eyes === 1) {
    paint(rows, 4, 4, "h", "S");
    paint(rows, 7, 4, "h", "S");
  } else if (eyes === 2) {
    paint(rows, 4, 5, "S", "E");
    paint(rows, 7, 5, "S", "E");
    paint(rows, 4, 6, "E", "S");
    paint(rows, 7, 6, "E", "S");
  }
  if (accessory !== "none") {
    for (const [x, y, char] of ACCESSORY_CELLS[accessory]) {
      // Glasses sit on the face only; headphones and the cap cover hair and background.
      paint(rows, x, y, char, accessory === "glasses" ? "SE" : ".Hh");
    }
  }

  const skin = SPRITE_SKIN[look];
  return {
    rows: rows.map((row) => row.join("")),
    palette: {
      ".": tile,
      H: hair.hair,
      h: hair.shade,
      S: skin.skin,
      s: skin.shade,
      E: skin.eyes,
      M: skin.mouth,
      T: top,
      G: skin.lens,
      P: skin.gear,
      C: cap,
    },
  };
}

/** The notched square: the box without one cell at each corner. */
function notched(size: number): string {
  const far = size - 1;
  return `M1 0H${far}V1H${size}V${far}H${far}V${size}H1V${far}H0V1H1Z`;
}

export function renderAvatar(seed: string, _initials: string, look: LookId, px: number): string {
  const pixelLook: PixelLook = isPixelLook(look) ? look : "pixel-light";
  const box = Math.max(AVATAR_CELLS, Math.round(px));
  const sprite = avatarSprite(seed, pixelLook);
  const tile = sprite.palette["."];
  // The tile is drawn notched under the sprite, so the sprite's own background cells stay empty.
  const cells = Object.fromEntries(Object.entries(sprite.palette).filter(([char]) => char !== "."));
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${box}" height="${box}" viewBox="0 0 ${AVATAR_CELLS} ${AVATAR_CELLS}" ` +
    `shape-rendering="crispEdges"><path d="${notched(AVATAR_CELLS)}" fill="${tile}"/>` +
    `${spriteRects({ rows: sprite.rows, palette: cells })}</svg>`
  );
}
