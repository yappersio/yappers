// Horizon's worlds (design-system 4.4 "Backdrop", 5.3.4, 11.10): every place
// framed so its horizon sits on the arc's apex, baked once per place, look,
// window size and pixel ratio into the texture cache with its frosted copy.
//
// - An artwork is cropped from the full picture as the mockup frames it
//   (`.scene-tokyo`, `.scene-istanbul`: the picture stretched over a box that
//   puts the city's horizon on the apex); a generated place is the pack's
//   scene (art/renderPlace.ts) rasterised once.
// - Worlds are taller than the window (`WORLD_BLEED` above and below), so a
//   portal can roll them about the pivot without showing an edge.
// - The frost (the mockup's `backdrop-filter: blur(30px) saturate(190%)
//   brightness(.80)`) is the world blurred once in the effects worker at an
//   eighth of its size; the saturation and dimming are applied where a frost
//   pane draws it (`paintFrost`), so the glass is baked (T2), never live.
// - A beacon's lens shows the artwork as the mockup crops it (`thumbFor`), cut
//   once from the decoded picture into a small image.
//
// Slots are painted through `bitmaprenderer` canvases fed with clones of the
// cached bitmaps, never with drawImage copies of whole worlds. Raw numbers of
// the mockup's framing are allowed here (plan 6.6).

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { TextureCache } from "../../theme/themePack";
import { decodeImage, rasterizeSvg } from "../../ui/art/artRaster";
import { ARTWORK_SIZE, ARTWORK_SOURCE, type ArtworkId } from "../../ui/art/artworks";
import { derivePlace, placeKey } from "../../ui/art/placeModel";
import { bake } from "../../ui/portal/effectsClient";
import { textureKey } from "../../ui/portal/textureCache";
import { currentWorldTarget, normalizeWorldTarget, type WorldTarget } from "../../ui/portal/worldBakeQueue";
import { HORIZON_ART_VERSION } from "./artVersion";
import { renderScene } from "./art/renderPlace";
import { APEX_Y, WORLD_BLEED, placeScene } from "./geometry";

export type HorizonTextureKind = "horizon-world" | "horizon-glass";

/** The frost is blurred at this fraction of the world (T1, T2). */
const GLASS_DOWNSCALE = 8;
/** The mockup's `--glass-blur`. */
const GLASS_BLUR_CSS = 30;
/** The frost's grade (`saturate(var(--glass-saturate)) brightness(var(--glass-dim))`). */
const FROST_FILTER = "saturate(1.9) brightness(0.8)";
/** Lens pictures are cut at this edge (a 58 px beacon at 2x). */
const LENS_PX = 128;

interface SceneBox {
  left: number;
  top: number;
  w: number;
  h: number;
}

/** A crop of a picture, in fractions of it. */
interface Crop {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The mockup's picture boxes at 1440 x 900 (`.scene-tokyo`, `.scene-istanbul`). */
const ARTWORK_SCENE: Readonly<Record<ArtworkId, SceneBox>> = {
  tokyo: { left: -479, top: -287, w: 2_322, h: 1_300 },
  istanbul: { left: -1_328, top: -622, w: 2_858, h: 1_600 },
};

/**
 * The lens crops of `thumbFor` as fractions of the picture: Tokyo `auto 360%`
 * at 67% 18%, Istanbul `auto 420%` at 57% 44%, in a square lens.
 */
const ARTWORK_LENS: Readonly<Record<ArtworkId, Crop>> = {
  tokyo: lensCrop(3.6, 0.67, 0.18),
  istanbul: lensCrop(4.2, 0.57, 0.44),
};

function lensCrop(zoom: number, px: number, py: number): Crop {
  const aspect = ARTWORK_SIZE.w / ARTWORK_SIZE.h;
  const w = zoom * aspect;
  const h = zoom;
  return { x: ((w - 1) * px) / w, y: ((h - 1) * py) / h, w: 1 / w, h: 1 / h };
}

/** The world's box in CSS px: the window's width, and its height with the bleed above and below. */
function worldRegion(target: { width: number; height: number }): {
  top: number;
  w: number;
  h: number;
} {
  const h = target.height + WORLD_BLEED.top + WORLD_BLEED.bottom;
  return { top: -WORLD_BLEED.top, w: target.width, h };
}

function devicePx(value: number, dpr: number): number {
  return Math.max(1, Math.round(value * dpr));
}

/**
 * The texture key of a place's world or frost for `target`, framed with its
 * horizon at `apexY` (the shell's apex unless a stage frames it lower); a
 * generated place's key carries the generator's version.
 */
export function horizonKey(
  kind: HorizonTextureKind,
  place: PlaceRef,
  target: WorldTarget,
  apexY = APEX_Y,
): string {
  target = normalizeWorldTarget(target);
  const region = worldRegion(target);
  const base =
    place.kind === "generated" ? `${placeKey(place)}@${HORIZON_ART_VERSION}` : placeKey(place);
  const id = apexY === APEX_Y ? base : `${base}^${Math.round(apexY)}`;
  return textureKey({
    look: target.look,
    kind,
    placeKey: id,
    width: devicePx(region.w, target.dpr),
    height: devicePx(region.h, target.dpr),
    dpr: target.dpr,
  });
}

// ---------------------------------------------------------------------------
// Baking.

/** The full artworks, decoded while a bake needs them and let go when none does. */
const decoded = new Map<ArtworkId, { image: Promise<HTMLImageElement>; users: number }>();

async function withArtwork<T>(
  id: ArtworkId,
  use: (image: HTMLImageElement) => Promise<T>,
): Promise<T> {
  let entry = decoded.get(id);
  if (entry === undefined) {
    entry = { image: decodeImage(ARTWORK_SOURCE[id]), users: 0 };
    decoded.set(id, entry);
  }
  entry.users += 1;
  try {
    return await use(await entry.image);
  } finally {
    entry.users -= 1;
    if (entry.users === 0 && decoded.get(id) === entry) decoded.delete(id);
  }
}

/** An artwork framed for `target`: the picture's part under the world's box, at device pixels. */
function renderArtwork(id: ArtworkId, target: WorldTarget, apexY: number): Promise<ImageBitmap> {
  const region = worldRegion(target);
  const scene = placeScene(ARTWORK_SCENE[id], target.width, target.height, apexY);
  const scale = ARTWORK_SIZE.w / scene.w;
  const crop = {
    sx: (0 - scene.left) * scale,
    sy: (region.top - scene.top) * scale,
    sw: region.w * scale,
    sh: region.h * scale,
  };
  return withArtwork(id, (image) =>
    createImageBitmap(image, crop.sx, crop.sy, crop.sw, crop.sh, {
      resizeWidth: devicePx(region.w, target.dpr),
      resizeHeight: devicePx(region.h, target.dpr),
      resizeQuality: "high",
    }),
  );
}

function renderWorld(place: PlaceRef, target: WorldTarget, apexY: number): Promise<ImageBitmap> {
  if (place.kind === "artwork") return renderArtwork(place.id, target, apexY);
  const region = worldRegion(target);
  const frame = { width: target.width, height: target.height, apexY };
  const svg = renderScene(derivePlace(place), target.look, frame, region);
  return rasterizeSvg(svg, devicePx(region.w, target.dpr), devicePx(region.h, target.dpr));
}

/** False once the look, pixel ratio or window size moved on: the bake's result is dropped. */
function stillCurrent(target: WorldTarget): boolean {
  const now = currentWorldTarget();
  return (
    now.look === target.look &&
    now.dpr === target.dpr &&
    now.width === target.width &&
    now.height === target.height
  );
}

async function bakeFrost(
  worldKey: string,
  glassKey: string,
  target: WorldTarget,
  textures: TextureCache,
): Promise<void> {
  const clone = await textures.cloneForRenderer(worldKey);
  if (clone === null) return;
  const radius = (GLASS_BLUR_CSS * target.dpr) / GLASS_DOWNSCALE;
  const { width, height } = clone;
  const glass = await bake(
    { kind: "blur", width, height, downscale: GLASS_DOWNSCALE, radius, output: "reduced" },
    [clone],
  );
  if (stillCurrent(target)) textures.put(glassKey, glass, { worldGroup: worldKey });
  else glass.close();
}

const inFlight = new Map<string, Promise<{ world: string; glass: string } | null>>();

/**
 * Bakes a place's world and frost for `target` (framed with its horizon at
 * `apexY`) into `textures` unless they are there; resolves with both keys, or
 * null when the target moved on. Concurrent calls for one world share one
 * bake.
 */
export function bakeHorizonWorld(
  place: PlaceRef,
  textures: TextureCache,
  target: WorldTarget = currentWorldTarget(),
  apexY = APEX_Y,
): Promise<{ world: string; glass: string } | null> {
  target = normalizeWorldTarget(target);
  const world = horizonKey("horizon-world", place, target, apexY);
  const glass = horizonKey("horizon-glass", place, target, apexY);
  const running = inFlight.get(world);
  if (running !== undefined) return running;
  const unpinWorld = textures.pin(world);
  const unpinGlass = textures.pin(glass);
  const promise = (async () => {
    if (!textures.has(world)) {
      const bitmap = await renderWorld(place, target, apexY);
      if (!stillCurrent(target)) {
        bitmap.close();
        return null;
      }
      textures.put(world, bitmap, { worldGroup: world });
    }
    if (!textures.has(glass)) {
      await bakeFrost(world, glass, target, textures).catch(() => undefined);
    }
    return stillCurrent(target) ? { world, glass } : null;
  })().finally(() => {
    inFlight.delete(world);
    unpinWorld();
    unpinGlass();
  });
  inFlight.set(world, promise);
  return promise;
}

// ---------------------------------------------------------------------------
// Painting.

/** What each slot's world canvas shows now: its texture key. */
const painted = new WeakMap<HTMLCanvasElement, string>();
const paintGeneration = new WeakMap<HTMLCanvasElement, number>();

export function worldCanvasGeneration(canvas: HTMLCanvasElement): number {
  return paintGeneration.get(canvas) ?? 0;
}

/** Invalidate pending clones before releasing this canvas's own backing, never a cache original. */
export function clearWorldCanvas(canvas: HTMLCanvasElement): void {
  paintGeneration.set(canvas, (paintGeneration.get(canvas) ?? 0) + 1);
  painted.delete(canvas);
  canvas.width = 0;
  canvas.height = 0;
}

/** Whether `canvas` shows the world `key` (or is being given it). */
export function canvasShows(canvas: HTMLCanvasElement, key: string): boolean {
  return painted.get(canvas) === key;
}

/** Whether `canvas` shows any world yet. */
export function canvasPainted(canvas: HTMLCanvasElement): boolean {
  return painted.has(canvas);
}

/**
 * Shows the cached world `key` in a `bitmaprenderer` canvas (a clone of the
 * cached bitmap, so the cache keeps its own). Resolves false while the
 * texture is missing.
 */
export async function paintWorld(
  canvas: HTMLCanvasElement,
  key: string,
  textures: TextureCache,
): Promise<boolean> {
  const generation = (paintGeneration.get(canvas) ?? 0) + 1;
  paintGeneration.set(canvas, generation);
  if (painted.get(canvas) === key) return true;
  const clone = await textures.cloneForRenderer(key);
  if (clone === null) return false;
  if (paintGeneration.get(canvas) !== generation) {
    clone.close();
    return false;
  }
  let transferred = false;
  try {
    if (canvas.width !== clone.width) canvas.width = clone.width;
    if (canvas.height !== clone.height) canvas.height = clone.height;
    const renderer = canvas.getContext("bitmaprenderer");
    if (renderer === null) return false;
    renderer.transferFromImageBitmap(clone);
    transferred = true;
    painted.set(canvas, key);
    return true;
  } finally {
    if (!transferred) clone.close();
  }
}

/** A frost pane's box in window CSS px, and its corner radius. */
export interface FrostBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * Draws the part of the frost `glassKey` under `box` into a frost pane's
 * canvas at a quarter of the device resolution (the blur loses nothing), with
 * the glass grade. Returns false while the frost is missing.
 */
export function paintFrost(
  canvas: HTMLCanvasElement,
  glassKey: string,
  textures: TextureCache,
  box: FrostBox,
  target: { width: number; height: number; dpr: number },
): boolean {
  target = normalizeWorldTarget(target);
  const bitmap = textures.get(glassKey);
  if (bitmap === null) return false;
  const region = worldRegion(target);
  const w = Math.max(1, Math.round((box.w * target.dpr) / 4));
  const h = Math.max(1, Math.round((box.h * target.dpr) / 4));
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (ctx === null) return false;
  const sx = (box.x / region.w) * bitmap.width;
  const sy = ((box.y - region.top) / region.h) * bitmap.height;
  const sw = (box.w / region.w) * bitmap.width;
  const sh = (box.h / region.h) * bitmap.height;
  ctx.filter = FROST_FILTER;
  ctx.drawImage(bitmap, sx, sy, sw, sh, 0, 0, w, h);
  ctx.filter = "none";
  return true;
}

// ---------------------------------------------------------------------------
// Lens pictures.

const lensUrls = new Map<ArtworkId, Promise<string>>();

/**
 * A `blob:` URL of an artwork's lens, cut from the decoded picture (kept for
 * the session: two artworks, one size).
 */
export function artworkLensUrl(id: ArtworkId): Promise<string> {
  let url = lensUrls.get(id);
  if (url === undefined) {
    url = (async () => {
      const crop = ARTWORK_LENS[id];
      const bitmap = await withArtwork(id, (image) =>
        createImageBitmap(
          image,
          crop.x * ARTWORK_SIZE.w,
          crop.y * ARTWORK_SIZE.h,
          crop.w * ARTWORK_SIZE.w,
          crop.h * ARTWORK_SIZE.h,
          { resizeWidth: LENS_PX, resizeHeight: LENS_PX, resizeQuality: "high" },
        ),
      );
      const canvas = new OffscreenCanvas(LENS_PX, LENS_PX);
      canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
      bitmap.close();
      return URL.createObjectURL(await canvas.convertToBlob({ type: "image/png" }));
    })();
    lensUrls.set(id, url);
    url.catch(() => lensUrls.delete(id));
  }
  return url;
}
