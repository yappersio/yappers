// Baking recipes (design-system 5.3.3 T1, 5.3.5): static-but-expensive
// pictures become bitmaps once, in the effects worker, on OffscreenCanvas 2D:
// grade, duotone with halftone, blur by downscale, zoom-blur accumulation,
// mosaic grids, noise, streaks, rings, cloud banks and sprite rasterisation.
// Recipes are plain data (they cross `postMessage`), seeded where random, so
// the same recipe always bakes the same picture. The runner takes its
// drawing surfaces from the caller: the worker's OffscreenCanvas, the main
// thread's fallback at idle, or a recording fake in tests. Raw colours are
// allowed in this module (plan 6.6).

import { paintTransitRing } from "./bakeTransitRing";
import { fnv1a32, mulberry32 } from "../art/seed";

interface Size {
  width: number;
  height: number;
}

export type BakeRecipe =
  | (Size & { kind: "transit-ring"; radius: number; scale: number })
  | (Size & { kind: "grade"; brightness: number; saturate: number; contrast: number; tint?: Tint })
  | (Size & { kind: "duotone"; dark: string; light: string; halftone: number })
  /**
   * Blur by downscale: the picture at 1/`downscale`, edge-extended so the
   * blur never pulls transparency in at the borders, blurred and drawn back
   * up. `output: "reduced"` keeps the reduced size (a glass copy the layer
   * scales up), saving 1/downscale^2 of the memory.
   */
  | (Size & { kind: "blur"; downscale: number; radius: number; output?: "full" | "reduced" })
  | (Size & { kind: "zoom-blur"; cx: number; cy: number; strength: number; steps: number })
  | (Size & { kind: "mosaic"; cell: number })
  | (Size & { kind: "noise"; seed: string; alpha: number; mono: boolean })
  | (Size & { kind: "streaks"; seed: string; count: number; color: string; angle: number; length: number; lineWidth: number })
  | (Size & { kind: "rings"; cx: number; cy: number; radii: readonly number[]; color: string; lineWidth: number })
  | (Size & { kind: "clouds"; seed: string; banks: number; colors: readonly string[] })
  | { kind: "sprite"; cell: number; palette: readonly (string | null)[]; rows: readonly string[] };

/** A colour wash over a graded picture. */
export interface Tint {
  color: string;
  alpha: number;
}

export type BakeKind = BakeRecipe["kind"];

/** Recipes that process one input bitmap; the rest draw from nothing. */
const INPUT_KINDS: ReadonlySet<BakeKind> = new Set(["grade", "duotone", "blur", "zoom-blur", "mosaic"]);

export function bakeInputCount(recipe: BakeRecipe): number {
  return INPUT_KINDS.has(recipe.kind) ? 1 : 0;
}

/** The 2D context both OffscreenCanvas and a DOM canvas provide. */
export type Bake2D = OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D;

export interface BakeSurface {
  /** Drawable into another surface's context. */
  readonly canvas: CanvasImageSource & { width: number; height: number };
  readonly ctx: Bake2D;
}

export type SurfaceFactory = (width: number, height: number) => BakeSurface;

/** The largest edge a bake may have. */
export const BAKE_MAX_EDGE = 8_192;

function reducedSize(recipe: Size & { downscale: number }): Size {
  const factor = Math.max(1, recipe.downscale);
  return {
    width: Math.max(1, Math.round(recipe.width / factor)),
    height: Math.max(1, Math.round(recipe.height / factor)),
  };
}

export function bakeSize(recipe: BakeRecipe): Size {
  if (recipe.kind === "sprite") {
    const columns = recipe.rows.reduce((max, row) => Math.max(max, row.length), 0);
    return { width: columns * recipe.cell, height: recipe.rows.length * recipe.cell };
  }
  if (recipe.kind === "blur" && recipe.output === "reduced") return reducedSize(recipe);
  return { width: recipe.width, height: recipe.height };
}

/** Draws `source` (`w` x `h`) at (pad, pad) with its edge pixels stretched outward over the pad. */
function extendEdges(ctx: Bake2D, source: CanvasImageSource, w: number, h: number, pad: number): void {
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(source, pad, pad);
  if (pad <= 0) return;
  const right = pad + w;
  const bottom = pad + h;
  ctx.drawImage(source, 0, 0, 1, h, 0, pad, pad, h);
  ctx.drawImage(source, w - 1, 0, 1, h, right, pad, pad, h);
  ctx.drawImage(source, 0, 0, w, 1, pad, 0, w, pad);
  ctx.drawImage(source, 0, h - 1, w, 1, pad, bottom, w, pad);
  ctx.drawImage(source, 0, 0, 1, 1, 0, 0, pad, pad);
  ctx.drawImage(source, w - 1, 0, 1, 1, right, 0, pad, pad);
  ctx.drawImage(source, 0, h - 1, 1, 1, 0, bottom, pad, pad);
  ctx.drawImage(source, w - 1, h - 1, 1, 1, right, bottom, pad, pad);
}

/** Throws when a recipe cannot bake (a bad size or a missing input). */
export function validateRecipe(recipe: BakeRecipe, inputs: readonly unknown[]): void {
  const { width, height } = bakeSize(recipe);
  const valid = (edge: number) => Number.isInteger(edge) && edge > 0 && edge <= BAKE_MAX_EDGE;
  if (!valid(width) || !valid(height)) throw new RangeError(`bake ${recipe.kind}: bad size ${width}x${height}`);
  if (inputs.length < bakeInputCount(recipe)) throw new RangeError(`bake ${recipe.kind}: missing input`);
}

/** [r, g, b] of `#rgb` or `#rrggbb`; anything else is black. */
export function parseHex(color: string): [number, number, number] {
  const hex = color.startsWith("#") ? color.slice(1) : color;
  const full = hex.length === 3 ? [...hex].map((digit) => digit + digit).join("") : hex;
  if (!/^[0-9a-f]{6}$/i.test(full)) return [0, 0, 0];
  const value = Number.parseInt(full, 16);
  return [(value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff];
}

function luminance(r: number, g: number, b: number): number {
  return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
}

/**
 * Bakes `recipe` into a new surface (the first one the factory makes) and
 * returns it; process recipes take `inputs[0]`, which the caller owns.
 */
export function runBake(recipe: BakeRecipe, inputs: readonly CanvasImageSource[], surface: SurfaceFactory): BakeSurface {
  validateRecipe(recipe, inputs);
  const { width, height } = bakeSize(recipe);
  const out = surface(width, height);
  const ctx = out.ctx;
  switch (recipe.kind) {
    case "transit-ring":
      paintTransitRing(ctx, surface(width, height), recipe.radius, recipe.scale);
      break;
    case "grade": {
      ctx.filter = `brightness(${recipe.brightness}) saturate(${recipe.saturate}) contrast(${recipe.contrast})`;
      ctx.drawImage(inputs[0], 0, 0, width, height);
      ctx.filter = "none";
      if (recipe.tint !== undefined) {
        ctx.globalAlpha = recipe.tint.alpha;
        ctx.fillStyle = recipe.tint.color;
        ctx.fillRect(0, 0, width, height);
        ctx.globalAlpha = 1;
      }
      break;
    }
    case "duotone":
      duotone(ctx, inputs[0], recipe, surface);
      break;
    case "blur": {
      const reduced = reducedSize(recipe);
      // A Gaussian blur reaches about three radii; the pad covers that and one pixel more.
      const pad = recipe.radius > 0 ? Math.ceil(recipe.radius * 3) + 1 : 0;
      const base = surface(reduced.width, reduced.height);
      base.ctx.imageSmoothingEnabled = true;
      base.ctx.imageSmoothingQuality = "high";
      base.ctx.drawImage(inputs[0], 0, 0, reduced.width, reduced.height);
      const padded = surface(reduced.width + 2 * pad, reduced.height + 2 * pad);
      extendEdges(padded.ctx, base.canvas, reduced.width, reduced.height, pad);
      const blurred = surface(padded.canvas.width, padded.canvas.height);
      blurred.ctx.filter = `blur(${recipe.radius}px)`;
      blurred.ctx.drawImage(padded.canvas, 0, 0);
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(blurred.canvas, pad, pad, reduced.width, reduced.height, 0, 0, width, height);
      break;
    }
    case "zoom-blur": {
      const steps = Math.max(1, Math.round(recipe.steps));
      const cx = recipe.cx * width;
      const cy = recipe.cy * height;
      // A running average: step k is drawn at 1/(k+1), so every step ends
      // with weight 1/steps and an opaque input stays opaque.
      for (let step = 0; step < steps; step += 1) {
        ctx.globalAlpha = 1 / (step + 1);
        const scale = 1 + (recipe.strength * step) / steps;
        ctx.setTransform(scale, 0, 0, scale, cx - cx * scale, cy - cy * scale);
        ctx.drawImage(inputs[0], 0, 0, width, height);
      }
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.globalAlpha = 1;
      break;
    }
    case "mosaic": {
      const cell = Math.max(1, Math.round(recipe.cell));
      const small = surface(Math.max(1, Math.ceil(width / cell)), Math.max(1, Math.ceil(height / cell)));
      small.ctx.drawImage(inputs[0], 0, 0, small.canvas.width, small.canvas.height);
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(small.canvas, 0, 0, small.canvas.width * cell, small.canvas.height * cell);
      break;
    }
    case "noise": {
      const image = ctx.createImageData(width, height);
      const random = mulberry32(fnv1a32(recipe.seed));
      const alpha = Math.round(Math.max(0, Math.min(1, recipe.alpha)) * 255);
      const data = image.data;
      for (let index = 0; index < data.length; index += 4) {
        const grey = Math.floor(random() * 256);
        data[index] = grey;
        data[index + 1] = recipe.mono ? grey : Math.floor(random() * 256);
        data[index + 2] = recipe.mono ? grey : Math.floor(random() * 256);
        data[index + 3] = alpha;
      }
      ctx.putImageData(image, 0, 0);
      break;
    }
    case "streaks": {
      const random = mulberry32(fnv1a32(recipe.seed));
      const dx = Math.cos(recipe.angle);
      const dy = Math.sin(recipe.angle);
      ctx.strokeStyle = recipe.color;
      ctx.lineWidth = recipe.lineWidth;
      ctx.lineCap = "round";
      for (let index = 0; index < recipe.count; index += 1) {
        const x = random() * width;
        const y = random() * height;
        const length = recipe.length * (0.4 + random() * 0.6);
        ctx.globalAlpha = 0.25 + random() * 0.75;
        ctx.beginPath();
        ctx.moveTo(x, y);
        ctx.lineTo(x + dx * length, y + dy * length);
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
      break;
    }
    case "rings": {
      ctx.strokeStyle = recipe.color;
      ctx.lineWidth = recipe.lineWidth;
      for (const radius of recipe.radii) {
        ctx.beginPath();
        ctx.arc(recipe.cx * width, recipe.cy * height, radius, 0, Math.PI * 2);
        ctx.stroke();
      }
      break;
    }
    case "clouds":
      clouds(ctx, recipe, width, height);
      break;
    case "sprite": {
      recipe.rows.forEach((row, y) => {
        for (let x = 0; x < row.length; x += 1) {
          const index = Number.parseInt(row[x], 36);
          const colour = Number.isNaN(index) ? null : recipe.palette[index] ?? null;
          if (colour === null) continue;
          ctx.fillStyle = colour;
          ctx.fillRect(x * recipe.cell, y * recipe.cell, recipe.cell, recipe.cell);
        }
      });
      break;
    }
  }
  return out;
}

/** Maps luminance onto two colours; with `halftone`, dots of the light colour sized by luminance. */
function duotone(
  ctx: Bake2D,
  input: CanvasImageSource,
  recipe: Extract<BakeRecipe, { kind: "duotone" }>,
  surface: SurfaceFactory,
): void {
  const { width, height } = recipe;
  const dark = parseHex(recipe.dark);
  const light = parseHex(recipe.light);
  const source = surface(width, height);
  source.ctx.drawImage(input, 0, 0, width, height);
  const image = source.ctx.getImageData(0, 0, width, height);
  const data = image.data;
  if (recipe.halftone <= 0) {
    for (let index = 0; index < data.length; index += 4) {
      const l = luminance(data[index], data[index + 1], data[index + 2]);
      data[index] = dark[0] + (light[0] - dark[0]) * l;
      data[index + 1] = dark[1] + (light[1] - dark[1]) * l;
      data[index + 2] = dark[2] + (light[2] - dark[2]) * l;
    }
    ctx.putImageData(image, 0, 0);
    return;
  }
  const cell = Math.max(2, Math.round(recipe.halftone));
  ctx.fillStyle = recipe.dark;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = recipe.light;
  for (let y = 0; y < height; y += cell) {
    for (let x = 0; x < width; x += cell) {
      const centre = ((Math.min(height - 1, y + (cell >> 1)) * width + Math.min(width - 1, x + (cell >> 1))) * 4);
      const l = luminance(data[centre], data[centre + 1], data[centre + 2]);
      const radius = (cell / 2) * Math.sqrt(l) * 1.15;
      if (radius < 0.35) continue;
      ctx.beginPath();
      ctx.arc(x + cell / 2, y + cell / 2, radius, 0, Math.PI * 2);
      ctx.fill();
    }
  }
}

/**
 * Cel-shaded cumulus banks (design-system 11.6): lobes filled from the base
 * colour (`colors[0]`, the shaded valley) up to the highlight cap (the last
 * colour), each ramp step smaller and higher. No turbulence.
 */
function clouds(ctx: Bake2D, recipe: Extract<BakeRecipe, { kind: "clouds" }>, width: number, height: number): void {
  const random = mulberry32(fnv1a32(recipe.seed));
  const steps = recipe.colors.length;
  if (steps === 0) return;
  for (let bank = 0; bank < recipe.banks; bank += 1) {
    const baseY = height * (0.25 + (0.6 * (bank + random() * 0.5)) / Math.max(1, recipe.banks));
    const left = random() * width * 0.7 - width * 0.1;
    const span = width * (0.3 + random() * 0.4);
    const lobes = 6 + Math.floor(random() * 7);
    const radii = Array.from({ length: lobes }, () => span * (0.06 + random() * 0.08));
    for (let step = 0; step < steps; step += 1) {
      const shrink = 1 - step * (0.5 / steps);
      const lift = step * (span * 0.02);
      ctx.fillStyle = recipe.colors[step];
      ctx.beginPath();
      for (let lobe = 0; lobe < lobes; lobe += 1) {
        const x = left + (span * (lobe + 0.5)) / lobes;
        const arch = Math.sin((Math.PI * (lobe + 0.5)) / lobes);
        const r = radii[lobe] * (0.7 + arch * 0.6) * shrink;
        const y = baseY - arch * span * 0.05 - lift;
        ctx.moveTo(x + r, y);
        ctx.arc(x, y, r, 0, Math.PI * 2);
      }
      ctx.fill();
    }
  }
}
