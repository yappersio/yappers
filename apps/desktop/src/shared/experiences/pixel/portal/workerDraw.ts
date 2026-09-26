// Pixel City's worker programs (design-system 4.5 "Portal: Block rebuild",
// 5.3.5): the block rebuild drawn entirely in the effects worker on one
// OffscreenCanvas covering everything under the skyline bar, no DOM per
// block. This module runs inside the worker: pure drawing, no DOM, no React.
//
// `space` is the full rebuild (1100 ms): each 48 px block dithers the old
// place in over the UI, de-resolves (sharp, dithered mosaic, 24 px mosaic,
// bevelled block), sinks into the blueprint void while the new place's
// block drops in from above with a hard shadow and two sparks, lands,
// re-resolves and dithers out (the mockup's `paintPortal`, block by block
// from the bottom-left origin). `quick` (480 ms) dithers the old place in,
// steps its mosaic over to the new one and dithers out. Both draw from two
// pictures: a place's scene grid (one pixel per 24 px cell, drawn without
// smoothing) or a picture spanning the area (an artwork's crop), or a flat
// void colour where a picture is missing. Mosaic colours are computed here
// at create, from the pictures themselves, or read from the grids the params
// carry (the artworks' precomputed ones). A review freeze draws one frame
// of the same program on the main thread (`spacePortal.ts`).

import { registerWorkerDraw, type WorkerDrawInput, type WorkerFrame, type WorkerProgram } from "../../../ui/portal/workerDrawRegistry";
import {
  BAYER,
  BLOCK_PX,
  MOSAIC_PX,
  PORTAL_DURATION_MS,
  PORTAL_MS,
  PORTAL_REVEAL_AT_MS,
  QUICK_MS,
  QUICK_REVEAL_AT_MS,
  SPARK_MS,
  SPARK_POOL,
  SPARK_STEPS,
  blockState,
  blockTiming,
  sparkStart,
  type BlockState,
  type BlockTiming,
} from "./curves";

/** The blueprint void seen between blocks, its grid and its rivet (the mockup's `--surface-void`, `--void-grid`). */
const VOID = "#123f68";
const VOID_GRID = "#2c6ea3";
const VOID_DOT = "#5b9bd0";
const BEVEL = { light: "rgba(255, 255, 255, 0.2)", dark: "rgba(0, 0, 0, 0.22)" };
const BEVEL_NEW = { light: "rgba(255, 255, 255, 0.24)", dark: "rgba(0, 0, 0, 0.2)" };
const BEVEL_LANDED = { light: "rgba(255, 250, 230, 0.5)", dark: "rgba(0, 0, 0, 0.2)" };
const SINK_SHADE = { a5: "rgba(0, 0, 0, 0.2)", sunk: "rgba(0, 0, 0, 0.42)" };
/** The dropping block's lift (px) and hard shadow per state. */
const DROP: Partial<Record<BlockState, { lift: number; shadow: string }>> = {
  a6: { lift: 24, shadow: "rgba(4, 12, 20, 0.45)" },
  b1: { lift: 14, shadow: "rgba(4, 12, 20, 0.42)" },
  b2: { lift: 6, shadow: "rgba(4, 12, 20, 0.4)" },
};
const SPARK = { core: "#ffffff", glow: "rgba(255, 255, 255, 0.5)" };
/** The mockup's jitter seed and spark seed. */
const JITTER_SEED = 99;
const SPARK_SEED = 5;

/** The mockup's seeded generator (`rng`). */
function lcg(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

type Mode = "grid" | "picture" | "flat";

interface Picture {
  bitmap: ImageBitmap | null;
  /** CSS px of the area the bitmap spans from its top left corner. */
  spanW: number;
  spanH: number;
  smooth: boolean;
  /** The 24 px mosaic colours, row by row, and the 48 px block colours. */
  fine: string[];
  coarse: string[];
}

interface Block {
  x: number;
  y: number;
  w: number;
  h: number;
  /** The block's column and row. */
  c: number;
  r: number;
  timing: BlockTiming;
  sparks: Spark[];
}

interface Spark {
  x: number;
  y: number;
  dx: number;
  dy: number;
  /** When it starts, in ms of the timeline (reaching `b2`), relative to its block's own delay. */
  at: number;
}

function num(params: WorkerDrawInput["params"], name: string, fallback: number): number {
  const value = params[name];
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function text(params: WorkerDrawInput["params"], name: string, fallback: string): string {
  const value = params[name];
  return typeof value === "string" ? value : fallback;
}

function rgb(r: number, g: number, b: number): string {
  return `rgb(${Math.round(r)}, ${Math.round(g)}, ${Math.round(b)})`;
}

/** The mosaic colours of a picture: fine 24 px cells, coarse 48 px blocks (the mean of four). */
function mosaic(bitmap: ImageBitmap | null, spanW: number, spanH: number, smooth: boolean, cols: number, rows: number, flat: string) {
  const fine: string[] = [];
  const coarse: string[] = [];
  const blockCols = Math.ceil(cols / 2);
  const blockRows = Math.ceil(rows / 2);
  if (bitmap === null) {
    return { fine: new Array<string>(cols * rows).fill(flat), coarse: new Array<string>(blockCols * blockRows).fill(flat) };
  }
  const small = new OffscreenCanvas(cols, rows);
  const ctx = small.getContext("2d");
  if (ctx === null) return { fine: new Array<string>(cols * rows).fill(flat), coarse: new Array<string>(blockCols * blockRows).fill(flat) };
  ctx.imageSmoothingEnabled = smooth;
  ctx.imageSmoothingQuality = "high";
  const sw = (bitmap.width * cols * MOSAIC_PX) / spanW;
  const sh = (bitmap.height * rows * MOSAIC_PX) / spanH;
  ctx.drawImage(bitmap, 0, 0, sw, sh, 0, 0, cols, rows);
  const data = ctx.getImageData(0, 0, cols, rows).data;
  for (let index = 0; index < cols * rows; index += 1) fine.push(rgb(data[index * 4], data[index * 4 + 1], data[index * 4 + 2]));
  for (let r = 0; r < blockRows; r += 1) {
    for (let c = 0; c < blockCols; c += 1) {
      const sum = [0, 0, 0];
      let count = 0;
      for (let i = 0; i < 2; i += 1) {
        for (let j = 0; j < 2; j += 1) {
          const y = Math.min(rows - 1, r * 2 + i);
          const x = Math.min(cols - 1, c * 2 + j);
          const at = (y * cols + x) * 4;
          sum[0] += data[at];
          sum[1] += data[at + 1];
          sum[2] += data[at + 2];
          count += 1;
        }
      }
      coarse.push(rgb(sum[0] / count, sum[1] / count, sum[2] / count));
    }
  }
  return { fine, coarse };
}

/**
 * A picture's mosaic from given grids (an artwork's precomputed palette and
 * cells, the mockup's `MOSAIC`), read by each cell's place in the area.
 */
function givenMosaic(params: WorkerDrawInput["params"], side: "a" | "b", cols: number, rows: number) {
  const palette = text(params, `${side}Palette`, "").split(",");
  const alphabet = text(params, "alphabet", "");
  const grid = (name: "Fine" | "Coarse", gridCols: number, gridRows: number, outCols: number, outRows: number) => {
    const cells = text(params, `${side}${name}`, "");
    const out: string[] = [];
    for (let row = 0; row < outRows; row += 1) {
      for (let col = 0; col < outCols; col += 1) {
        const cell = cells[Math.floor((row * gridRows) / outRows) * gridCols + Math.floor((col * gridCols) / outCols)] ?? "0";
        out.push(`#${palette[alphabet.indexOf(cell)] ?? "000000"}`);
      }
    }
    return out;
  };
  return {
    fine: grid("Fine", num(params, "fineCols", 60), num(params, "fineRows", 34), cols, rows),
    coarse: grid("Coarse", num(params, "coarseCols", 30), num(params, "coarseRows", 17), Math.ceil(cols / 2), Math.ceil(rows / 2)),
  };
}

/** The 25, 50 and 75 % dither masks (4 px dots on an 8 px tile) as clip paths over one block. */
function ditherPaths(size: number, k: number): Record<25 | 50 | 75, Path2D> {
  const tile = 8 * k;
  const q = 4 * k;
  const paths = { 25: new Path2D(), 50: new Path2D(), 75: new Path2D() };
  for (let y = 0; y < size; y += tile) {
    for (let x = 0; x < size; x += tile) {
      paths[25].rect(x + q, y + q, q, q);
      paths[50].rect(x + q, y, q, q);
      paths[50].rect(x, y + q, q, q);
      paths[75].rect(x, y, q, q);
      paths[75].rect(x + q, y, q, q);
      paths[75].rect(x, y + q, q, q);
    }
  }
  return paths;
}

/** Everything a frame needs, precomputed from the input. */
function setup(input: WorkerDrawInput) {
  const { params, dpr } = input;
  const k = dpr;
  const areaW = num(params, "areaW", input.width / k);
  const areaH = num(params, "areaH", input.height / k);
  const cols = Math.ceil(areaW / BLOCK_PX);
  const rows = Math.ceil(areaH / BLOCK_PX);
  const fineCols = cols * 2;
  const fineRows = rows * 2;
  const flat = text(params, "flat", VOID);
  let next = 0;
  const picture = (side: "a" | "b"): Picture => {
    const mode = text(params, `${side}Mode`, "flat") as Mode;
    const bitmap = mode === "flat" ? null : (input.bitmaps[next++] ?? null);
    const spanW = num(params, `${side}SpanW`, areaW);
    const spanH = num(params, `${side}SpanH`, areaH);
    const smooth = mode === "picture";
    const given = text(params, `${side}Fine`, "") !== "";
    const colours = given ? givenMosaic(params, side, fineCols, fineRows) : mosaic(bitmap, spanW, spanH, smooth, fineCols, fineRows, flat);
    return { bitmap, spanW, spanH, smooth, ...colours };
  };
  const a = picture("a");
  const b = picture("b");
  const originX = num(params, "originX", MOSAIC_PX);
  const originY = num(params, "originY", areaH - MOSAIC_PX);
  const maxD = Math.hypot(areaW - originX, originY) || 1;
  const jitter = lcg(JITTER_SEED);
  const sparkRandom = lcg(SPARK_SEED);
  const blocks: Block[] = [];
  for (let r = 0; r < rows; r += 1) {
    for (let c = 0; c < cols; c += 1) {
      const j = jitter();
      const bayer = BAYER[(r % 4) * 4 + (c % 4)] / 16;
      const d = Math.hypot(c * BLOCK_PX + BLOCK_PX / 2 - originX, r * BLOCK_PX + BLOCK_PX / 2 - originY) / maxD;
      const timing = blockTiming(bayer, d, j);
      const x = Math.round(c * BLOCK_PX * k);
      const y = Math.round(r * BLOCK_PX * k);
      const sparks: Spark[] = [0, 1].map((index) => {
        const side = index % 2 === 1 ? 1 : -1;
        return {
          dx: side * (6 + Math.round(sparkRandom() * 8) * 2),
          dy: -(4 + Math.round(sparkRandom() * 7) * 2),
          x: c * BLOCK_PX + (side > 0 ? 44 : 0) + Math.round(sparkRandom() * 4) * 2 * side,
          y: r * BLOCK_PX + 44 - Math.round(sparkRandom() * 8) * 2,
          at: sparkStart(timing) * PORTAL_MS - index * 40,
        };
      });
      blocks.push({
        x,
        y,
        w: Math.round((c + 1) * BLOCK_PX * k) - x,
        h: Math.round((r + 1) * BLOCK_PX * k) - y,
        c,
        r,
        timing,
        sparks,
      });
    }
  }
  const size = Math.ceil(BLOCK_PX * k) + 1;
  return { k, a, b, cols, fineCols, fineRows, blocks, masks: ditherPaths(size, k) };
}

type Setup = ReturnType<typeof setup>;

// ---------------------------------------------------------------------------
// Drawing one block's parts.

function sharp(ctx: OffscreenCanvasRenderingContext2D, picture: Picture, block: Block): void {
  const { bitmap } = picture;
  if (bitmap === null) {
    ctx.fillStyle = picture.fine[0] ?? VOID;
    ctx.fillRect(block.x, block.y, block.w, block.h);
    return;
  }
  const scaleX = bitmap.width / picture.spanW;
  const scaleY = bitmap.height / picture.spanH;
  ctx.imageSmoothingEnabled = picture.smooth;
  ctx.drawImage(
    bitmap,
    block.c * BLOCK_PX * scaleX,
    block.r * BLOCK_PX * scaleY,
    BLOCK_PX * scaleX,
    BLOCK_PX * scaleY,
    block.x,
    block.y,
    block.w,
    block.h,
  );
}

/** The block's four 24 px mosaic cells. */
function fineMosaic(ctx: OffscreenCanvasRenderingContext2D, s: Setup, picture: Picture, block: Block): void {
  const halfW = Math.round(block.w / 2);
  const halfH = Math.round(block.h / 2);
  for (let i = 0; i < 2; i += 1) {
    for (let j = 0; j < 2; j += 1) {
      const row = Math.min(s.fineRows - 1, block.r * 2 + i);
      const col = Math.min(s.fineCols - 1, block.c * 2 + j);
      ctx.fillStyle = picture.fine[row * s.fineCols + col] ?? VOID;
      ctx.fillRect(block.x + j * halfW, block.y + i * halfH, j === 0 ? halfW : block.w - halfW, i === 0 ? halfH : block.h - halfH);
    }
  }
}

function bevel(ctx: OffscreenCanvasRenderingContext2D, x: number, y: number, w: number, h: number, t: number, colours: { light: string; dark: string }): void {
  ctx.fillStyle = colours.dark;
  ctx.fillRect(x, y + h - t, w, t);
  ctx.fillRect(x + w - t, y, t, h);
  ctx.fillStyle = colours.light;
  ctx.fillRect(x, y, w, t);
  ctx.fillRect(x, y, t, h);
}

/** The bevelled 48 px block of a picture's colour at `x, y`, scaled about its centre, shaded. */
function coarseBlock(
  ctx: OffscreenCanvasRenderingContext2D,
  s: Setup,
  picture: Picture,
  block: Block,
  options: { scale?: number; lift?: number; shade?: string; bevel: { light: string; dark: string } },
): void {
  const scale = options.scale ?? 1;
  const w = block.w * scale;
  const h = block.h * scale;
  const x = block.x + (block.w - w) / 2;
  const y = block.y + (block.h - h) / 2 - (options.lift ?? 0) * s.k;
  ctx.fillStyle = picture.coarse[block.r * Math.ceil(s.fineCols / 2) + block.c] ?? VOID;
  ctx.fillRect(x, y, w, h);
  if (options.shade !== undefined) {
    ctx.fillStyle = options.shade;
    ctx.fillRect(x, y, w, h);
  }
  bevel(ctx, x, y, w, h, 4 * s.k * scale, options.bevel);
}

function voidCell(ctx: OffscreenCanvasRenderingContext2D, s: Setup, block: Block): void {
  ctx.fillStyle = VOID;
  ctx.fillRect(block.x, block.y, block.w, block.h);
  ctx.fillStyle = VOID_GRID;
  ctx.fillRect(block.x, block.y, block.w, 2 * s.k);
  ctx.fillRect(block.x, block.y, 2 * s.k, block.h);
  ctx.fillStyle = VOID_DOT;
  ctx.fillRect(block.x + 22 * s.k, block.y + 22 * s.k, 4 * s.k, 4 * s.k);
}

/** Draws `paint` through a dither mask over the block. */
function dithered(ctx: OffscreenCanvasRenderingContext2D, s: Setup, block: Block, mask: 25 | 50 | 75, paint: () => void): void {
  ctx.save();
  ctx.translate(block.x, block.y);
  ctx.clip(s.masks[mask]);
  ctx.translate(-block.x, -block.y);
  paint();
  ctx.restore();
}

/** One block in `state` (the mockup's `.pc` state classes). */
function drawBlock(ctx: OffscreenCanvasRenderingContext2D, s: Setup, block: Block, state: BlockState): void {
  const { a, b } = s;
  switch (state) {
    case "none":
    case "gone":
      return;
    case "in25":
      return dithered(ctx, s, block, 25, () => sharp(ctx, a, block));
    case "in50":
      return dithered(ctx, s, block, 50, () => sharp(ctx, a, block));
    case "in75":
      return dithered(ctx, s, block, 75, () => sharp(ctx, a, block));
    case "a1":
      return sharp(ctx, a, block);
    case "a2":
      sharp(ctx, a, block);
      return dithered(ctx, s, block, 50, () => fineMosaic(ctx, s, a, block));
    case "a3":
      return fineMosaic(ctx, s, a, block);
    case "a4":
      return coarseBlock(ctx, s, a, block, { bevel: BEVEL });
    case "a5":
      voidCell(ctx, s, block);
      return coarseBlock(ctx, s, a, block, { scale: 0.84, shade: SINK_SHADE.a5, bevel: BEVEL });
    case "a6":
    case "b1":
    case "b2": {
      voidCell(ctx, s, block);
      coarseBlock(ctx, s, a, block, { scale: 0.64, shade: SINK_SHADE.sunk, bevel: BEVEL });
      const drop = DROP[state];
      if (drop === undefined) return;
      ctx.fillStyle = drop.shadow;
      ctx.fillRect(block.x, block.y, block.w, block.h);
      return coarseBlock(ctx, s, b, block, { lift: drop.lift, bevel: BEVEL_NEW });
    }
    case "b3":
      return coarseBlock(ctx, s, b, block, { bevel: BEVEL_LANDED });
    case "b4":
      return coarseBlock(ctx, s, b, block, { bevel: BEVEL_NEW });
    case "b5":
      return fineMosaic(ctx, s, b, block);
    case "b6":
      sharp(ctx, b, block);
      return dithered(ctx, s, block, 50, () => fineMosaic(ctx, s, b, block));
    case "b7":
      return sharp(ctx, b, block);
    case "o75":
      return dithered(ctx, s, block, 75, () => sharp(ctx, b, block));
    case "o50":
      return dithered(ctx, s, block, 50, () => sharp(ctx, b, block));
    case "o25":
      return dithered(ctx, s, block, 25, () => sharp(ctx, b, block));
  }
}

/** A spark `p` of the way through its flight (4 steps; fading in its last 40 %). */
function drawSpark(ctx: OffscreenCanvasRenderingContext2D, s: Setup, spark: Spark, p: number): void {
  const step = Math.floor(p * SPARK_STEPS) / SPARK_STEPS;
  const fade = p < 0.6 ? 1 : 1 - Math.floor(((p - 0.6) / 0.4) * SPARK_STEPS) / SPARK_STEPS;
  if (fade <= 0) return;
  const unit = 2 * s.k;
  const x = (spark.x + spark.dx * step) * s.k;
  const y = (spark.y + spark.dy * step) * s.k;
  ctx.globalAlpha = fade;
  ctx.fillStyle = SPARK.glow;
  ctx.fillRect(x + 2 * unit, y, unit, unit);
  ctx.fillRect(x - 2 * unit, y, unit, unit);
  ctx.fillRect(x, y + 2 * unit, unit, unit);
  ctx.fillRect(x, y - 2 * unit, unit, unit);
  ctx.fillStyle = SPARK.core;
  ctx.fillRect(x - unit, y, 3 * unit, unit);
  ctx.fillRect(x, y - unit, unit, 3 * unit);
  ctx.globalAlpha = 1;
}

const ELEVATED: ReadonlySet<BlockState> = new Set(["a6", "b1", "b2", "b3"]);

/** The full rebuild's frame at `ms` of its timeline. */
function rebuildFrame(ctx: OffscreenCanvasRenderingContext2D, s: Setup, ms: number): void {
  const t = ms / PORTAL_MS;
  ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  const raised: Array<[Block, BlockState]> = [];
  for (const block of s.blocks) {
    const state = blockState(block.timing, t);
    if (ELEVATED.has(state)) raised.push([block, state]);
    else drawBlock(ctx, s, block, state);
  }
  for (const [block, state] of raised) drawBlock(ctx, s, block, state);
  let live = 0;
  for (const block of s.blocks) {
    for (const spark of block.sparks) {
      const p = (ms - spark.at) / SPARK_MS;
      if (p < 0 || p >= 1) continue;
      if (live >= SPARK_POOL) return;
      live += 1;
      drawSpark(ctx, s, spark, p);
    }
  }
}

/** The quick portal's frame: dither in by 100, mosaic over to the new place by 300, dither out by 480. */
function quickFrame(ctx: OffscreenCanvasRenderingContext2D, s: Setup, ms: number): void {
  ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  for (const block of s.blocks) {
    const { a0, d0 } = block.timing;
    // The block's own offsets, compressed into the quick timeline.
    const inAt = Math.min(70, a0 * 400);
    const outAt = 360 + Math.min(60, (d0 - 0.63) * 160);
    let state: BlockState;
    if (ms < inAt) state = "none";
    else if (ms < inAt + 10) state = "in25";
    else if (ms < inAt + 20) state = "in50";
    else if (ms < inAt + 30) state = "in75";
    else if (ms < 100) state = "a1";
    else if (ms < 150) state = "a2";
    else if (ms < 200) state = "a3";
    else if (ms < 250) state = "b6";
    else if (ms < 300) state = "b5";
    else if (ms < 340) state = "b6";
    else if (ms < outAt) state = "b7";
    else if (ms < outAt + 20) state = "o75";
    else if (ms < outAt + 40) state = "o50";
    else if (ms < outAt + 60) state = "o25";
    else state = "gone";
    // 200 to 250: the new mosaic dithers in over the old one.
    if (ms >= 200 && ms < 250) {
      fineMosaic(ctx, s, s.a, block);
      dithered(ctx, s, block, 50, () => fineMosaic(ctx, s, s.b, block));
    } else {
      drawBlock(ctx, s, block, state);
    }
  }
}

function program(revealAt: number, duration: number, draw: (ctx: OffscreenCanvasRenderingContext2D, s: Setup, ms: number) => void): WorkerProgram {
  return {
    revealAt,
    duration,
    create(input): WorkerFrame {
      const s = setup(input);
      return (ctx, t) => draw(ctx, s, t);
    },
  };
}

registerWorkerDraw("pixel", {
  space: program(PORTAL_REVEAL_AT_MS, PORTAL_DURATION_MS, rebuildFrame),
  quick: program(QUICK_REVEAL_AT_MS, QUICK_MS, quickFrame),
});
