// Pixel City's drawing helpers (design-system 4.5, 11.6; the mockup's
// "Pixel art helpers"): character-grid sprites and colour grids, written out
// as crisp SVG with one `<rect>` per horizontal run of one colour (so a
// sprite of 12 x 12 cells costs a few dozen nodes) or as RGBA bytes for a
// canvas of one pixel per cell. Everything here is pure and worker-safe.

/** A sprite's colours by row character; `.` is the background when present. */
export type SpritePalette = Readonly<Record<string, string>>;

/** A sprite: rows of equal length, one character per art pixel. */
export interface Sprite {
  rows: readonly string[];
  palette: SpritePalette;
}

/** The mockup's seeded generator (`rng`): a 32-bit LCG in [0, 1). */
export function lcg(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

/** A grid of colour cells (the mockup's `Grid`); `null` is transparent. */
export class PixelGrid {
  readonly w: number;
  readonly h: number;
  readonly cells: (string | null)[];

  constructor(w: number, h: number) {
    this.w = w;
    this.h = h;
    this.cells = new Array<string | null>(w * h).fill(null);
  }

  set(x: number, y: number, colour: string | null | undefined): void {
    const cx = Math.floor(x);
    const cy = Math.floor(y);
    if (colour == null || cx < 0 || cy < 0 || cx >= this.w || cy >= this.h) return;
    this.cells[cy * this.w + cx] = colour;
  }

  get(x: number, y: number): string | null {
    return this.cells[y * this.w + x] ?? null;
  }

  rect(x: number, y: number, w: number, h: number, colour: string): void {
    for (let row = y; row < y + h; row += 1) {
      for (let column = x; column < x + w; column += 1) this.set(column, row, colour);
    }
  }

  /** Rows `y0` to `y1` (exclusive) across the whole width. */
  band(y0: number, y1: number, colour: string): void {
    this.rect(0, y0, this.w, y1 - y0, colour);
  }

  /** A checkerboard row of `a` and `b` (the dither between two bands). */
  dither(y: number, a: string, b: string, x0 = 0, x1 = this.w): void {
    for (let x = x0; x < x1; x += 1) this.set(x, y, (x + y) % 2 === 1 ? a : b);
  }

  disc(cx: number, cy: number, r: number, colour: string): void {
    for (let y = -r; y <= r; y += 1) {
      for (let x = -r; x <= r; x += 1) if (x * x + y * y <= r * r + r * 0.6) this.set(cx + x, cy + y, colour);
    }
  }

  /** Stamps a sprite with its top left at (ox, oy); its background is not stamped. */
  sprite(sprite: Sprite, ox: number, oy: number): void {
    sprite.rows.forEach((row, y) => {
      for (let x = 0; x < row.length; x += 1) {
        const char = row[x];
        if (char === "." || char === " ") continue;
        this.set(ox + x, oy + y, sprite.palette[char]);
      }
    });
  }
}

/**
 * Sky bands from `stops` ([first row, colour], ...) down to `y1`, with a
 * dither row where one band meets the next (the mockup's `skyStops`).
 */
export function skyStops(grid: PixelGrid, stops: ReadonlyArray<readonly [number, string]>, y1: number): void {
  stops.forEach(([y0, colour], index) => {
    const next = stops[index + 1];
    const end = next === undefined ? y1 : next[0];
    grid.band(y0, end, colour);
    if (next !== undefined) grid.dither(end - 1, colour, next[1]);
  });
}

/** One `<rect>` per horizontal run of one colour, in cell units. */
function runs(w: number, h: number, colourAt: (x: number, y: number) => string | null): string {
  let out = "";
  for (let y = 0; y < h; y += 1) {
    let x = 0;
    while (x < w) {
      const colour = colourAt(x, y);
      if (colour === null) {
        x += 1;
        continue;
      }
      let end = x + 1;
      while (end < w && colourAt(end, y) === colour) end += 1;
      out += `<rect x="${x}" y="${y}" width="${end - x}" height="1" fill="${colour}"/>`;
      x = end;
    }
  }
  return out;
}

/** The rects of a sprite in its own cell units (its background included when it has one). */
export function spriteRects(sprite: Sprite): string {
  const h = sprite.rows.length;
  const w = sprite.rows[0]?.length ?? 0;
  const background = sprite.palette["."];
  const fill = background === undefined ? "" : `<rect width="${w}" height="${h}" fill="${background}"/>`;
  return (
    fill +
    runs(w, h, (x, y) => {
      const char = sprite.rows[y]?.[x] ?? ".";
      return char === "." || char === " " ? null : (sprite.palette[char] ?? null);
    })
  );
}

/** The rects of a grid in its own cell units. */
export function gridRects(grid: PixelGrid): string {
  return runs(grid.w, grid.h, (x, y) => grid.get(x, y));
}

/** A standalone SVG document of a grid, `w` x `h` px, cells scaled to cover it (centred). */
export function gridSvg(grid: PixelGrid, w: number, h: number): string {
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${grid.w} ${grid.h}" ` +
    `preserveAspectRatio="xMidYMid slice" shape-rendering="crispEdges">${gridRects(grid)}</svg>`
  );
}

/** A sprite's width and height in cells. */
export function spriteSize(sprite: Sprite): { w: number; h: number } {
  return { w: sprite.rows[0]?.length ?? 0, h: sprite.rows.length };
}

/** `#rrggbb` to its channels. */
export function channels(hex: string): [number, number, number] {
  return [Number.parseInt(hex.slice(1, 3), 16), Number.parseInt(hex.slice(3, 5), 16), Number.parseInt(hex.slice(5, 7), 16)];
}

/** A grid's cells as RGBA bytes, row by row (transparent where empty), for `ImageData`. */
export function gridPixels(grid: PixelGrid): Uint8ClampedArray<ArrayBuffer> {
  const bytes = new Uint8ClampedArray(grid.w * grid.h * 4);
  const cache = new Map<string, [number, number, number]>();
  grid.cells.forEach((colour, index) => {
    if (colour === null) return;
    let rgb = cache.get(colour);
    if (rgb === undefined) {
      rgb = channels(colour);
      cache.set(colour, rgb);
    }
    const at = index * 4;
    bytes[at] = rgb[0];
    bytes[at + 1] = rgb[1];
    bytes[at + 2] = rgb[2];
    bytes[at + 3] = 255;
  });
  return bytes;
}
