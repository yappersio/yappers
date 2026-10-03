// Open Sky's pictures and layers, shared by the world backdrop and the
// portals (design-system 4.1, 5.3.3, 5.3.4):
//
//   - painting a world into a world slot: the place (the baked world bitmap,
//     1.5 % oversized like the mockup's `.world__img`), its tilt-shift copy
//     (the mockup's `.world__img--soft`, blurred once at paint time, masked
//     in CSS) and the baked glass (T2) under the title strip's pills; the
//     dusk grade of the artworks;
//   - the portal's per-look textures, baked once at idle and kept in the
//     texture cache: the cloud veil and the cloud rim (the mockup's
//     `veilSVG` and `rimSVG`, turbulence and all), the ray annulus and the
//     warm glow ring;
//   - small DOM helpers for layers (`data-portal-layer`, built hidden).
//
// Nothing here runs in an animation window: painting happens when a place's
// bitmap lands or during a portal's Prepare. Raw colours and durations are
// allowed in this module (plan 6.6).

import type { LookId } from "../../../theme/experiences";
import type { TextureCache } from "../../../theme/themePack";
import { rasterizeSvg } from "../../../ui/art/artRaster";
import type { LayerAnimation } from "../../../ui/motion/choreograph";
import { EXPERIENCE_SPRINGS } from "../../../ui/motion/springs";
import { requestQuietIdle } from "../../../ui/portal/appQuiet";
import { textureKey } from "../../../ui/portal/textureCache";
import { worldDpr } from "../../../ui/portal/worldBakeQueue";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import {
  PAL_DAY,
  PAL_DUSK,
  f1,
  fadePal,
  idSource,
  lerp,
  massLobes,
  massSVG,
  xorshiftRng,
  type CloudPalette,
} from "../art/renderPlace";
import { SKY_ART_VERSION } from "../artVersion";
import { RIM_R0, RIM_SIZE, VEIL_H, VEIL_W } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

// ---------------------------------------------------------------------------
// World slots.

/** The world slot parts the backdrop renders and this module paints. */
export const WORLD_PARTS = { place: "place", soft: "soft" } as const;

/** Where the tilt-shift copy starts, as a fraction of the world's height (its mask is clear above). */
const SOFT_FROM = 0.44;

/** What each slot shows now: its world texture key, so a repaint of the same world is skipped. */
const paintedSlots = new WeakMap<HTMLElement, string>();
const paintGeneration = new WeakMap<HTMLElement, number>();

export function worldSlotGeneration(slot: HTMLElement): number {
  return paintGeneration.get(slot) ?? 0;
}

/** The slot owns these canvas pixels; cached bitmaps remain owned by the cache. */
export function clearWorldSlot(slot: HTMLElement): void {
  paintGeneration.set(slot, worldSlotGeneration(slot) + 1);
  paintedSlots.delete(slot);
  for (const canvas of slot.querySelectorAll<HTMLCanvasElement>("canvas")) {
    canvas.width = 0;
    canvas.height = 0;
  }
}

/** Dusk grade of an artwork (design-system 11.10): the day painting at golden hour turning to night. */
function gradeDusk(ctx: CanvasRenderingContext2D, width: number, height: number): void {
  ctx.save();
  ctx.globalCompositeOperation = "multiply";
  const sky = ctx.createLinearGradient(0, 0, 0, height);
  sky.addColorStop(0, "#2a2d6c");
  sky.addColorStop(0.55, "#6c4f8e");
  sky.addColorStop(1, "#8a6a8e");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, width, height);
  ctx.globalCompositeOperation = "soft-light";
  ctx.fillStyle = "#e0907f";
  ctx.globalAlpha = 0.25;
  ctx.fillRect(0, 0, width, height);
  ctx.restore();
}

/** Grades a canvas that shows an artwork for the dusk look (the place windows' crops). */
export function gradeCanvasDusk(canvas: HTMLCanvasElement): void {
  const ctx = canvas.getContext("2d");
  if (ctx !== null) gradeDusk(ctx, canvas.width, canvas.height);
}

function sizeCanvas(canvas: HTMLCanvasElement, width: number, height: number): CanvasRenderingContext2D | null {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  return canvas.getContext("2d");
}

/**
 * Draws the world `key` into a slot's place and tilt-shift canvases.
 * `artwork`: an artwork, which the dusk look grades (generated places are
 * drawn in dusk already). Returns false while the texture is missing.
 */
export function paintWorldSlot(
  slot: HTMLElement,
  key: string,
  textures: TextureCache,
  look: LookId,
  artwork: boolean,
  dpr: number,
): boolean {
  // A same-key preparation still claims the slot, invalidating a previous local fade's cleanup.
  paintGeneration.set(slot, worldSlotGeneration(slot) + 1);
  if (paintedSlots.get(slot) === key) return true;
  const bitmap = textures.get(key);
  if (bitmap === null) return false;
  const place = slot.querySelector<HTMLCanvasElement>(`canvas[data-part="${WORLD_PARTS.place}"]`);
  const soft = slot.querySelector<HTMLCanvasElement>(`canvas[data-part="${WORLD_PARTS.soft}"]`);
  if (place === null || soft === null) return false;
  const dusk = look === "sky-dark" && artwork;
  const main = sizeCanvas(place, bitmap.width, bitmap.height);
  if (main !== null) {
    main.drawImage(bitmap, 0, 0);
    if (dusk) gradeDusk(main, bitmap.width, bitmap.height);
  }
  paintSoft(soft, bitmap, worldDpr(dpr), dusk);
  paintedSlots.set(slot, key);
  return true;
}

/**
 * Draws a world's tilt-shift copy (the mockup's `.world__img--soft`). It
 * shows only below 44 % (its mask), and blurred, so it is kept at half
 * resolution and only for that part (styles/skins/shell-sky.css places it).
 */
function paintSoft(soft: HTMLCanvasElement, bitmap: ImageBitmap, dpr: number, dusk: boolean): void {
  const top = Math.round(bitmap.height * SOFT_FROM);
  const ctx = sizeCanvas(soft, bitmap.width / 2, (bitmap.height - top) / 2);
  if (ctx === null) return;
  ctx.filter = `blur(${f1(1.5 * dpr)}px) saturate(0.92)`;
  ctx.drawImage(bitmap, 0, top, bitmap.width, bitmap.height - top, 0, 0, soft.width, soft.height);
  ctx.filter = "none";
  if (dusk) gradeDusk(ctx, soft.width, soft.height);
}

/** Whether `slot` shows any world yet. */
export function slotPainted(slot: HTMLElement): boolean {
  return paintedSlots.has(slot);
}

/** Whether `slot` already shows the world `key`. */
export function slotShows(slot: HTMLElement, key: string): boolean {
  return paintedSlots.get(slot) === key;
}

/** The glass copy is drawn at this fraction of the window: it is blurred, so detail is never lost. */
const GLASS_SCALE = 0.25;

/**
 * Draws the baked glass (T2): the world's blurred copy at the glass material
 * (the mockup's `backdrop-filter: blur(16px) saturate(1.5)`), graded at dusk.
 */
export function paintGlass(
  canvas: HTMLCanvasElement,
  glassKey: string,
  textures: TextureCache,
  look: LookId,
  artwork: boolean,
  size: { width: number; height: number },
): boolean {
  const bitmap = textures.get(glassKey);
  if (bitmap === null) return false;
  const width = size.width * GLASS_SCALE;
  const height = size.height * GLASS_SCALE;
  const ctx = sizeCanvas(canvas, width, height);
  if (ctx === null) return false;
  ctx.filter = "saturate(1.5)";
  ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  ctx.filter = "none";
  if (look === "sky-dark" && artwork) gradeDusk(ctx, canvas.width, canvas.height);
  return true;
}

/** Draws a cached world texture into a fresh canvas (the portal's copies of worlds A and B). */
export function drawTexture(
  canvas: HTMLCanvasElement,
  key: string,
  textures: TextureCache,
  options: { filter?: string; dusk?: boolean } = {},
): boolean {
  const bitmap = textures.get(key);
  if (bitmap === null) return false;
  const ctx = sizeCanvas(canvas, bitmap.width, bitmap.height);
  if (ctx === null) return false;
  if (options.filter !== undefined) ctx.filter = options.filter;
  ctx.drawImage(bitmap, 0, 0);
  ctx.filter = "none";
  if (options.dusk === true) gradeDusk(ctx, bitmap.width, bitmap.height);
  return true;
}

/**
 * Draws the world `key` into a canvas of `width` x `height` device pixels,
 * cropped to fill it around the focal point (`focus`, fractions of the
 * world): the onboarding stage and the Home hero.
 */
export function drawWorldCover(
  canvas: HTMLCanvasElement,
  key: string,
  textures: TextureCache,
  size: { width: number; height: number },
  options: { dusk: boolean; focus?: { x: number; y: number } },
): boolean {
  const bitmap = textures.get(key);
  if (bitmap === null) return false;
  const ctx = sizeCanvas(canvas, size.width, size.height);
  if (ctx === null) return false;
  const scale = Math.max(canvas.width / bitmap.width, canvas.height / bitmap.height);
  const sw = canvas.width / scale;
  const sh = canvas.height / scale;
  const focus = options.focus ?? { x: 0.5, y: 0.5 };
  const sx = Math.min(bitmap.width - sw, Math.max(0, focus.x * bitmap.width - sw / 2));
  const sy = Math.min(bitmap.height - sh, Math.max(0, focus.y * bitmap.height - sh / 2));
  ctx.drawImage(bitmap, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
  if (options.dusk) gradeDusk(ctx, canvas.width, canvas.height);
  return true;
}

// ---------------------------------------------------------------------------
// The portal's clouds (the mockup's CLOUDS section, fixed seeds).

function cloudsOf(look: LookId): CloudPalette {
  return look === "sky-dark" ? PAL_DUSK : PAL_DAY;
}

/** A part of an SVG in its own units (a bake step's tile). */
export interface SvgRegion {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * The feTurbulence edge that makes the veil and rim fluffy (the mockup's
 * FLUFF). With `region`, the filter works on that part only (its noise is in
 * user space, so the tiles of one picture join seamlessly): a bake step then
 * costs its tile, not the whole picture.
 */
function fluff(id: string, frequency: number, scale: number, seed: number, region?: SvgRegion): string {
  const box =
    region === undefined
      ? `x="-10%" y="-10%" width="120%" height="120%"`
      : `filterUnits="userSpaceOnUse" x="${region.x - scale}" y="${region.y - scale}" width="${region.w + 2 * scale}" height="${region.h + 2 * scale}"`;
  return (
    `<filter id="${id}" ${box} color-interpolation-filters="sRGB">` +
    `<feTurbulence type="fractalNoise" baseFrequency="${frequency}" numOctaves="3" seed="${seed}" result="n"/>` +
    `<feDisplacementMap in="SourceGraphic" in2="n" scale="${scale}" xChannelSelector="R" yChannelSelector="G"/></filter>`
  );
}

/**
 * Whether a cloud mass's lobes (and its fluffy edge, `margin`) reach into
 * `region`: a tile's SVG leaves the others out (they still draw their
 * random numbers, so every tile is part of the same picture).
 */
function reaches(lobes: readonly { x: number; y: number; r: number }[], region: SvgRegion | undefined, margin: number): boolean {
  if (region === undefined) return true;
  return lobes.some(
    (lobe) =>
      lobe.x + lobe.r + margin >= region.x &&
      lobe.x - lobe.r - margin <= region.x + region.w &&
      lobe.y + lobe.r + margin >= region.y &&
      lobe.y - lobe.r - margin <= region.y + region.h,
  );
}

/** The veil's sky behind its clouds, top to base. */
const VEIL_SKY: Readonly<Record<"day" | "dusk", readonly [string, string, string]>> = {
  day: ["#6f9ad3", "#a7bddf", "#d3d8e6"],
  dusk: ["#2a2d6c", "#6c4f8e", "#b98a9a"],
};

/** The wipe: a cloudscape riding in from the left, hazy far rows and crisp near rows (`veilSVG`). */
export function veilSvg(look: LookId, region?: SvgRegion): string {
  const rnd = xorshiftRng(11);
  const ids = idSource("v");
  const light: [number, number] = [-0.5, -0.86];
  const base = cloudsOf(look);
  const [top, middle, bottom] = VEIL_SKY[look === "sky-dark" ? "dusk" : "day"];
  let body =
    `<defs><linearGradient id="veilSky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${top}"/>` +
    `<stop offset=".45" stop-color="${middle}"/><stop offset="1" stop-color="${bottom}"/></linearGradient></defs>` +
    `<rect x="0" y="-60" width="${VEIL_W - 420}" height="${VEIL_H + 120}" fill="url(#veilSky)"/>`;
  const rows = [
    { y: 260, n: 9, w: [420, 620], h: [220, 320], lob: 26, r: [40, 90], fade: 0.5 },
    { y: 520, n: 10, w: [380, 560], h: [220, 300], lob: 26, r: [44, 96], fade: 0.3 },
    { y: 780, n: 11, w: [360, 540], h: [240, 320], lob: 28, r: [48, 104], fade: 0.14 },
    { y: 1_040, n: 12, w: [340, 520], h: [260, 340], lob: 30, r: [52, 110], fade: 0 },
  ] as const;
  for (const row of rows) {
    const palette = fadePal(base, row.fade);
    for (let index = 0; index < row.n; index += 1) {
      const x = (index + rnd() * 0.6) * (VEIL_W / row.n) - 60;
      if (x > VEIL_W - 260 && rnd() < 0.5) continue;
      const w = lerp(row.w[0], row.w[1], rnd());
      const h = lerp(row.h[0], row.h[1], rnd());
      const lobes = massLobes(rnd, x, row.y + rnd() * 40, w, h, row.lob, row.r[0], row.r[1]);
      const mass = massSVG(ids, rnd, lobes, light, palette);
      if (reaches(lobes, region, 16)) body += mass;
    }
  }
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${VEIL_W}" height="${VEIL_H}" viewBox="0 -50 ${VEIL_W} ${VEIL_H}">` +
    `<defs>${fluff("veilFluff", 0.022, 16, 3, region)}</defs><g filter="url(#veilFluff)">${body}</g></svg>`
  );
}

/** The iris rim: cloud masses around the opening, their domes lit by the place beyond (`rimSVG`). */
export function rimSvg(look: LookId, withFluff = true, region?: SvgRegion): string {
  const rnd = xorshiftRng(5);
  const ids = idSource("r");
  const centre = RIM_SIZE / 2;
  const base = cloudsOf(look);
  let body = "";
  const outer = 11;
  for (let index = 0; index < outer; index += 1) {
    const angle = ((index + rnd() * 0.5) / outer) * Math.PI * 2;
    const distance = RIM_R0 + 150 + rnd() * 50;
    const lobes = massLobes(
      rnd,
      centre + Math.cos(angle) * distance,
      centre + Math.sin(angle) * distance,
      300 + rnd() * 120,
      120 + rnd() * 50,
      22,
      40,
      86,
      angle + Math.PI,
    );
    const lx = -Math.cos(angle) * 0.7 - 0.3;
    const ly = -Math.sin(angle) * 0.7 - 0.55;
    const length = Math.hypot(lx, ly);
    const mass = massSVG(ids, rnd, lobes, [lx / length, ly / length], fadePal(base, 0.12));
    if (reaches(lobes, region, 12)) body += mass;
  }
  const inner = 14;
  for (let index = 0; index < inner; index += 1) {
    const angle = ((index + rnd() * 0.6) / inner) * Math.PI * 2;
    const distance = RIM_R0 + 40 + rnd() * 30;
    const lobes = massLobes(
      rnd,
      centre + Math.cos(angle) * distance,
      centre + Math.sin(angle) * distance,
      190 + rnd() * 90,
      70 + rnd() * 30,
      16,
      26,
      56,
      angle + Math.PI,
    );
    const mass = massSVG(ids, rnd, lobes, [-Math.cos(angle), -Math.sin(angle)], base, 0.25);
    if (reaches(lobes, region, 12)) body += mass;
  }
  const filter = withFluff ? `<defs>${fluff("rimFluff", 0.03, 12, 9, region)}</defs><g filter="url(#rimFluff)">` : "<g>";
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${RIM_SIZE}" height="${RIM_SIZE}" viewBox="0 0 ${RIM_SIZE} ${RIM_SIZE}">` +
    `${filter}${body}</g></svg>`
  );
}

// ---------------------------------------------------------------------------
// Baked portal textures (per look and pixel ratio, once, at idle).

export type SkyTextureKind = "sky-veil" | "sky-rim" | "sky-rays" | "sky-glow";

/** The CSS size of each texture at the reference window. */
export const TEXTURE_CSS: Readonly<Record<SkyTextureKind, { w: number; h: number }>> = {
  "sky-veil": { w: VEIL_W, h: VEIL_H },
  "sky-rim": { w: RIM_SIZE, h: RIM_SIZE },
  "sky-rays": { w: RIM_SIZE, h: RIM_SIZE },
  "sky-glow": { w: 820, h: 820 },
};

/**
 * The pixel ratio a texture bakes at: never above 1. The clouds, rays and
 * glow are soft and the iris shows them scaled up to four times anyway, so a
 * finer bake would only cost time and memory.
 */
function bakeScale(dpr: number): number {
  return Math.min(1, dpr);
}

export function skyTextureKey(kind: SkyTextureKind, look: LookId, dpr: number): string {
  const size = TEXTURE_CSS[kind];
  const scale = bakeScale(dpr);
  return textureKey({
    look,
    kind,
    placeKey: `sky@${SKY_ART_VERSION}`,
    width: Math.round(size.w * scale),
    height: Math.round(size.h * scale),
    dpr: scale,
  });
}

function canvasSurface(width: number, height: number): { canvas: OffscreenCanvas; ctx: OffscreenCanvasRenderingContext2D } {
  const canvas = new OffscreenCanvas(Math.max(1, Math.round(width)), Math.max(1, Math.round(height)));
  const ctx = canvas.getContext("2d");
  if (ctx === null) throw new Error("no 2D context");
  return { canvas, ctx };
}

/**
 * The ray annulus: repeating conic rays (the mockup's `.portal__rays`,
 * `rgba(255, 244, 214, .6)` bands 7.5 to 9 degrees of every 19) masked to
 * 0.96 to 1.9 of the rim radius.
 */
function paintRays(dpr: number): ImageBitmap {
  const size = RIM_SIZE * dpr;
  const { canvas, ctx } = canvasSurface(size, size);
  const centre = size / 2;
  const rays = ctx.createConicGradient(0, centre, centre);
  const period = 19;
  const colour = "rgba(255, 244, 214, 0.6)";
  const clear = "rgba(255, 244, 214, 0)";
  for (let start = 0; start < 360; start += period) {
    const at = (degrees: number) => Math.min(1, (start + degrees) / 360);
    rays.addColorStop(at(0), clear);
    rays.addColorStop(at(5), clear);
    rays.addColorStop(at(7.5), colour);
    rays.addColorStop(at(9), colour);
    rays.addColorStop(at(11.5), clear);
  }
  ctx.fillStyle = rays;
  ctx.fillRect(0, 0, size, size);
  ctx.globalCompositeOperation = "destination-in";
  const r = RIM_R0 * dpr;
  const mask = ctx.createRadialGradient(centre, centre, 0, centre, centre, r * 1.9);
  mask.addColorStop(0, "rgba(0, 0, 0, 0)");
  mask.addColorStop(0.96 / 1.9, "rgba(0, 0, 0, 0)");
  mask.addColorStop(1.08 / 1.9, "rgba(0, 0, 0, 1)");
  mask.addColorStop(1, "rgba(0, 0, 0, 0)");
  ctx.fillStyle = mask;
  ctx.fillRect(0, 0, size, size);
  return canvas.transferToImageBitmap();
}

/** The warm haze rimming the opening (the mockup's `.portal__glow`, 0.7 to 1.24 of the rim radius). */
function paintGlow(dpr: number): ImageBitmap {
  const size = TEXTURE_CSS["sky-glow"].w * dpr;
  const { canvas, ctx } = canvasSurface(size, size);
  const centre = size / 2;
  const r = RIM_R0 * dpr;
  const glow = ctx.createRadialGradient(centre, centre, 0, centre, centre, r * 1.24);
  glow.addColorStop(0, "rgba(255, 246, 222, 0)");
  glow.addColorStop(0.7 / 1.24, "rgba(255, 246, 222, 0)");
  glow.addColorStop(0.93 / 1.24, "rgba(255, 244, 214, 0.55)");
  glow.addColorStop(1, "rgba(255, 244, 214, 0)");
  ctx.fillStyle = glow;
  ctx.fillRect(0, 0, size, size);
  return canvas.transferToImageBitmap();
}

/** One bake step's tile, in pixels: about 8 ms of the clouds and their turbulence edge. */
const TILE = { w: 440, h: 170 } as const;

/** A bake's pace: `idle` steps wait for idle time and a quiet app; `urgent` ones (a portal's Prepare) do not. */
interface BakeJob {
  urgent: boolean;
  cancelled: boolean;
}

/** One step's own task: an idle callback with time left in a quiet app, or the next task when urgent. */
async function nextStep(job: BakeJob): Promise<void> {
  while (!job.urgent) {
    const enough = await new Promise<boolean>((resolve) => {
      requestQuietIdle((deadline) => resolve(deadline.timeRemaining() >= 8 || deadline.didTimeout));
    });
    if (job.cancelled || enough) return;
  }
  await new Promise<void>((resolve) => window.setTimeout(resolve, 0));
}

/**
 * Rasterises an SVG of `viewBox` into `width` x `height` pixels in tiles,
 * one tile per step: `svg(region)` draws only what reaches the region, so
 * no task runs long; null once the job is cancelled. A portal waiting for
 * the texture (an urgent job) takes everything still missing in one go.
 */
async function rasterizeInTiles(
  svg: (region: SvgRegion) => string,
  viewBox: SvgRegion,
  width: number,
  height: number,
  job: BakeJob,
): Promise<ImageBitmap | null> {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  const tileW = Math.ceil(w / Math.ceil(w / TILE.w));
  const tileH = Math.ceil(h / Math.ceil(h / TILE.h));
  const { canvas, ctx } = canvasSurface(w, h);
  const draw = async (left: number, top: number, cols: number, rows: number) => {
    const region = {
      x: viewBox.x + (left / w) * viewBox.w,
      y: viewBox.y + (top / h) * viewBox.h,
      w: (cols / w) * viewBox.w,
      h: (rows / h) * viewBox.h,
    };
    const box = `${region.x} ${region.y} ${region.w} ${region.h}`;
    const bitmap = await rasterizeSvg(svg(region).replace(/viewBox="[^"]*"/, `viewBox="${box}" preserveAspectRatio="none"`), cols, rows);
    ctx.drawImage(bitmap, left, top);
    bitmap.close();
  };
  for (let top = 0; top < h; top += tileH) {
    for (let left = 0; left < w; left += tileW) {
      await nextStep(job);
      if (job.cancelled) return null;
      if (job.urgent) {
        // The rest of this row of tiles, then every row below it, at once.
        await draw(left, top, w - left, Math.min(tileH, h - top));
        if (top + tileH < h) await draw(0, top + tileH, w, h - top - tileH);
        return canvas.transferToImageBitmap();
      }
      await draw(left, top, Math.min(tileW, w - left), Math.min(tileH, h - top));
    }
  }
  return canvas.transferToImageBitmap();
}

async function bakeTexture(kind: SkyTextureKind, look: LookId, dpr: number, job: BakeJob): Promise<ImageBitmap | null> {
  const size = TEXTURE_CSS[kind];
  const scale = bakeScale(dpr);
  switch (kind) {
    case "sky-veil":
      return rasterizeInTiles((tile) => veilSvg(look, tile), { x: 0, y: -50, w: VEIL_W, h: VEIL_H }, size.w * scale, size.h * scale, job);
    case "sky-rim":
      return rasterizeInTiles((tile) => rimSvg(look, true, tile), { x: 0, y: 0, w: RIM_SIZE, h: RIM_SIZE }, size.w * scale, size.h * scale, job);
    case "sky-rays":
      await nextStep(job);
      return job.cancelled ? null : paintRays(scale);
    case "sky-glow":
      await nextStep(job);
      return job.cancelled ? null : paintGlow(scale);
  }
}

interface Bake {
  key: string;
  job: BakeJob;
  done: Promise<string>;
}

const baking = new Map<string, Bake>();

function bake(kind: SkyTextureKind, look: LookId, dpr: number, textures: TextureCache, urgent: boolean): Bake | null {
  const key = skyTextureKey(kind, look, dpr);
  if (textures.get(key) !== null) return null;
  const running = baking.get(key);
  if (running !== undefined) {
    // A portal needing a texture the idle chain is baking hurries it along.
    if (urgent) running.job.urgent = true;
    return running;
  }
  const job: BakeJob = { urgent, cancelled: false };
  const done = bakeTexture(kind, look, dpr, job).then((bitmap) => {
    if (bitmap === null) throw new Error(`the ${kind} bake was cancelled`);
    textures.put(key, bitmap);
    return key;
  });
  const entry = { key, job, done };
  baking.set(key, entry);
  void done
    .catch(() => undefined)
    .finally(() => {
      if (baking.get(key) === entry) baking.delete(key);
    });
  return entry;
}

/** Bakes a portal texture now for a portal's Prepare (concurrent calls share one bake). */
export function ensureSkyTexture(kind: SkyTextureKind, look: LookId, dpr: number, textures: TextureCache): Promise<string> {
  return bake(kind, look, dpr, textures, true)?.done ?? Promise.resolve(skyTextureKey(kind, look, dpr));
}

/**
 * Every portal texture of a look, baked in small steps at idle while no
 * portal or experience switch runs (the world backdrop and the onboarding
 * stage schedule it when they mount). Returns the cancel: a look change or
 * an unmount stops the bakes it started, unless a portal hurried them.
 */
export function bakeSkyTexturesAtIdle(look: LookId, dpr: number, textures: TextureCache): () => void {
  const started: Bake[] = [];
  let cancelled = false;
  void (async () => {
    for (const kind of ["sky-rays", "sky-glow", "sky-rim", "sky-veil"] as const) {
      if (cancelled) return;
      const entry = bake(kind, look, dpr, textures, false);
      if (entry === null) continue;
      started.push(entry);
      await entry.done.catch(() => undefined);
    }
  })();
  return () => {
    cancelled = true;
    for (const entry of started) {
      if (entry.job.urgent) continue;
      entry.job.cancelled = true;
      // A later bake of the same texture starts afresh.
      if (baking.get(entry.key) === entry) baking.delete(entry.key);
    }
  };
}

// ---------------------------------------------------------------------------
// Layer DOM.

/** A layer of the portal root, built hidden (portal.css) with the pack's anatomy hooks. */
export function portalLayer(doc: Document, part: string): HTMLDivElement {
  const layer = doc.createElement("div");
  layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  layer.setAttribute("aria-hidden", "true");
  layer.dataset.scope = "sky-portal";
  layer.dataset.part = part;
  syncAnatomy(layer);
  return layer;
}

/**
 * A canvas showing a cached texture, sized in CSS px: a `bitmaprenderer`
 * fed a clone of the cached bitmap, so the portal shares the cache's pixels
 * instead of holding a copy.
 */
export async function textureCanvas(
  doc: Document,
  key: string | null,
  textures: TextureCache,
  css: { w: number; h: number },
): Promise<HTMLCanvasElement> {
  const canvas = doc.createElement("canvas");
  canvas.style.width = `${css.w}px`;
  canvas.style.height = `${css.h}px`;
  const clone = key === null ? null : await textures.cloneForRenderer(key);
  if (clone !== null) {
    const renderer = canvas.getContext("bitmaprenderer");
    if (renderer === null) clone.close();
    else renderer.transferFromImageBitmap(clone);
  }
  return canvas;
}

// ---------------------------------------------------------------------------
// Ambient loops of the world and the places row (design-system 5.4; the
// mockup's `world-drift`, `shadow-pass`, `birds-cross`, `flap` and `view-pan`
// keyframes). The backdrop builds them through `useAmbientLoop`, which
// pauses them in place; each is compositor-only (transform).

/** The living backdrop's drift (`--dur-drift`). */
const DRIFT_MS = 120_000;

/** The world's drift; the onboarding stage drifts less (`scale` 1.03, design-system 4.1.1). */
export function driftAnimations(elements: readonly Element[], scale = 1.04): Animation[] {
  return elements.map((element) =>
    element.animate(
      [{ transform: "scale(1) translate3d(0, 0, 0)" }, { transform: `scale(${scale}) translate3d(-12px, 3px, 0)` }],
      { duration: DRIFT_MS, easing: "ease-in-out", iterations: Infinity, direction: "alternate" },
    ),
  );
}

/**
 * The three cloud shadows sliding over the city (the mockup's `.world__shadows
 * i`): across the whole window, whatever its `width` (the mockup's 1600 px
 * end is 160 px past its 1440 px window). Plain pixels, so the compositor
 * runs them; the caller builds them again when the window's width settles.
 */
export const CLOUD_SHADOWS = [
  { y: 420, w: 520, ms: 95_000, delay: -20_000 },
  { y: 640, w: 680, ms: 120_000, delay: -75_000 },
  { y: 300, w: 420, ms: 80_000, delay: -50_000 },
] as const;

export function cloudShadowAnimations(elements: readonly Element[], width: number): Animation[] {
  return elements.flatMap((element, index) => {
    const shadow = CLOUD_SHADOWS[index];
    if (shadow === undefined) return [];
    return [
      element.animate([{ transform: "translateX(-60%)" }, { transform: `translateX(${Math.round(width + 160)}px)` }], {
        duration: shadow.ms,
        delay: shadow.delay,
        easing: "linear",
        iterations: Infinity,
      }),
    ];
  });
}

/**
 * A small flock crossing the sky band now and then, each bird flapping
 * (`birds-cross`, `flap`); it parks 80 px past the end edge of a window
 * `width` wide (the mockup's 1520 px at 1440).
 */
export function birdAnimations(flock: Element, birds: readonly Element[], width: number): Animation[] {
  const parked = `translate3d(${Math.round(width + 80)}px, 4px, 0)`;
  const cross = flock.animate(
    [
      { transform: "translate3d(-80px, 22px, 0)", offset: 0 },
      { transform: parked, offset: 0.6 },
      { transform: parked, offset: 1 },
    ],
    { duration: 46_000, delay: -12_000, easing: "linear", iterations: Infinity },
  );
  const delays = [0, -300, -550];
  const flaps = birds.map((bird, index) =>
    bird.animate([{ transform: "scaleY(1)" }, { transform: "scaleY(0.35)" }], {
      duration: 900,
      delay: delays[index] ?? 0,
      easing: "ease-in-out",
      iterations: Infinity,
      direction: "alternate",
    }),
  );
  return [cross, ...flaps];
}

/** A place window's inner view panning (`view-pan`, 24 s; the Home hero's over 60 s). */
export const HERO_PAN_MS = 60_000;

export function viewPanAnimation(view: Element, duration = 24_000): Animation {
  return view.animate([{ transform: "translate3d(0, 0, 0)" }, { transform: "translate3d(-7px, 1px, 0)" }], {
    duration,
    easing: "ease-in-out",
    iterations: Infinity,
    direction: "alternate",
  });
}

/** The refreshing Space's ring turning around its window (`spin`, 2.4 s; functional, not ambient). */
export function spinAnimation(ring: Element): Animation {
  return ring.animate([{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }], {
    duration: 2_400,
    easing: "linear",
    iterations: Infinity,
  });
}

/** The places row's windows glide to their new places on the pack's spring (`--ease-spring`). */
const FOLLOW = EXPERIENCE_SPRINGS.sky.spring;

/**
 * A window that a neighbour's change of size moved (the current window is
 * 42 px, the others 36) glides from where it was, `dx` px away, to its new
 * place (FLIP), so nothing in the row jumps.
 */
export function followLayer(element: Element, dx: number): LayerAnimation {
  return {
    element,
    keyframes: [{ transform: `translateX(${Math.round(dx * 100) / 100}px)` }, { transform: "translateX(0)" }],
    timing: { duration: FOLLOW.durationMs, easing: FOLLOW.linear },
  };
}

/**
 * Where each entry of a places row stands (its offset in the row), by key:
 * the entry's item id, or "more" for the "+N" window. Hidden entries are
 * left out.
 */
export function rowPositions(list: Element, keyOf: (entry: HTMLElement) => string | null): Map<string, number> {
  const positions = new Map<string, number>();
  for (const entry of list.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:not([data-overflow])')) {
    const key = keyOf(entry);
    if (key !== null) positions.set(key, entry.offsetLeft);
  }
  return positions;
}

/** A place change outside a portal (a route to Home): the new world fades in over the old (`--dur-slow`). */
export const WORLD_CROSSFADE_MS = 360;

export function crossfadeWorld(incoming: Element): Animation {
  return incoming.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: WORLD_CROSSFADE_MS,
    easing: "linear",
    fill: "forwards",
  });
}

// ---------------------------------------------------------------------------
// One-shots and functional loops of the pack's small decor (the mockup's
// `breathe`, `arrive-glow` and `tick-pop` keyframes).

/** The speaking ring's breath (`--dur-breathe`), phase-locked to the document timeline. */
const BREATHE_MS = 1_500;
/** `--ease-in-out`, on each half of the breath as the mockup's keyframes ease. */
const BREATHE_EASE = "cubic-bezier(0.65, 0, 0.35, 1)";

export function breatheAnimation(glow: Element): Animation {
  const animation = glow.animate(
    [
      { transform: "scale(1)", opacity: 0.25, easing: BREATHE_EASE },
      { transform: "scale(1.14)", opacity: 0.95, easing: BREATHE_EASE },
      { transform: "scale(1)", opacity: 0.25 },
    ],
    { duration: BREATHE_MS, iterations: Infinity },
  );
  // Phase-locked, so a mirror of the same avatar (the portal's footer mirror) breathes in step.
  const now = document.timeline.currentTime;
  if (typeof now === "number") animation.startTime = Math.floor(now / BREATHE_MS) * BREATHE_MS;
  return animation;
}

/** An arriving message group's sky tint fading out (`arrive-glow`, 1.6 s). */
export function arrivalTintAnimation(tint: Element): Animation {
  return tint.animate([{ opacity: 0.9 }, { opacity: 0 }], {
    duration: 1_600,
    easing: "cubic-bezier(0.22, 1, 0.36, 1)",
    fill: "both",
  });
}

/**
 * The peek's picture opening like an iris from under the card's nub (the
 * mockup's `.peek__win` clip-path, 12 % to 150 % over 520 ms).
 */
export function peekIrisAnimation(picture: Element, nubX: number): Animation {
  const at = `${Math.round(nubX * 10) / 10}px 0px`;
  return picture.animate([{ clipPath: `circle(12% at ${at})` }, { clipPath: `circle(150% at ${at})` }], {
    duration: 520,
    easing: "cubic-bezier(0.22, 1, 0.36, 1)",
  });
}

/** The delivered tick's pop (`tick-pop`, 420 ms on the spring). */
export function tickPopAnimation(glyph: Element): Animation {
  return glyph.animate([{ transform: "scale(0.7)" }, { transform: "scale(1)" }], {
    duration: 420,
    easing:
      "linear(0, 0.0575, 0.1946, 0.3677, 0.5451, 0.7063, 0.84, 0.9419, 1.0128, 1.0564, 1.0781, 1.0835, 1.078, 1.0662, 1.0516, 1.0369, 1.0235, 1.0126, 1.0043, 0.9986, 0.9951, 0.9934, 0.993, 0.9935, 0.9946, 0.9958, 0.997, 0.9981, 0.999, 0.9997, 1)",
  });
}
