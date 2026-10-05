// World bakes (design-system 5.3.4, 11.6). After startup, the world of
// every Space the account belongs to is baked at idle, one per idle
// callback, for the active look, window size and device pixel ratio, into
// `hub-art-cache` only (WebP), so a portal's Prepare never rasterises an SVG
// world and memory holds no world nobody shows. A world that is shown (the
// current place, a portal destination) is baked "resident": into the
// texture cache, with its blurred glass copy (T2) at 1/8 size, rebuilt when
// it was evicted. Every bake carries its target (look, size, pixel ratio)
// in its key, concurrent bakes of one key share one promise, a bake whose
// target is no longer current is dropped, and the queue schedules nothing
// when it is empty. The glass copy is the blur only: the material grade and
// luminance clamp of T2 are the pack's, applied where it draws the copy.

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { LOOKS, type LookId } from "../../theme/experiences";
import { getThemePack, loadPackKits } from "../../theme/packRegistry";
import { DEFAULT_ART_KIT } from "../../theme/themePack";
import { catalogBitmap } from "../art/catalogImages";
import { rasterizeSvg } from "../art/artRaster";
import { derivePlace, placeKey } from "../art/placeModel";
import { requestQuietIdle } from "./appQuiet";
import { artCacheDb } from "./artCacheDb";
import { effects } from "./effectsClient";
import { textureKey, textures } from "./textureCache";

/** The blurred glass copy: downscale to 1/8 and blur 3 px; stored at that size and drawn scaled up (T1, T2). */
const GLASS_DOWNSCALE = 8;
const GLASS_BLUR_PX = 3;
/** A window size is read once resizing has paused this long. */
const RESIZE_SETTLE_MS = 150;

export interface WorldTarget {
  look: LookId;
  /** CSS px of the window. */
  width: number;
  height: number;
  dpr: number;
}

/** Full-world pixels are bounded independently of the shell, text and Pixel grid. */
export const WORLD_DPR_MAX = 1.5;

export function worldDpr(dpr: number): number {
  return Number.isFinite(dpr) && dpr > 0 ? Math.min(dpr, WORLD_DPR_MAX) : 1;
}

/** All explicit and current world targets must share the same key and source pixel ratio. */
export function normalizeWorldTarget<T extends { dpr: number }>(target: T): Omit<T, "dpr"> & { dpr: number } {
  const dpr = worldDpr(target.dpr);
  return dpr === target.dpr ? target : { ...target, dpr };
}

/** `resident`: into the texture cache (shown now); `stored`: into `hub-art-cache` only (idle bakes). */
export type WorldBakeMode = "resident" | "stored";

// ---------------------------------------------------------------------------
// The window size, as a store that follows resizes once they settle.

export interface WindowSize {
  width: number;
  height: number;
}

function readWindowSize(): WindowSize {
  return { width: window.innerWidth, height: window.innerHeight };
}

let windowSize: WindowSize | null = null;
const sizeListeners = new Set<() => void>();
let settleTimer = 0;

function onResize(): void {
  window.clearTimeout(settleTimer);
  settleTimer = window.setTimeout(() => {
    const next = readWindowSize();
    if (windowSize !== null && next.width === windowSize.width && next.height === windowSize.height) return;
    windowSize = next;
    for (const listener of sizeListeners) listener();
  }, RESIZE_SETTLE_MS);
}

/** The window size for `useSyncExternalStore`; the resize listener exists only while subscribed. */
export const windowSizeStore = {
  subscribe(listener: () => void): () => void {
    if (sizeListeners.size === 0) window.addEventListener("resize", onResize);
    sizeListeners.add(listener);
    return () => {
      sizeListeners.delete(listener);
      if (sizeListeners.size > 0) return;
      window.removeEventListener("resize", onResize);
      window.clearTimeout(settleTimer);
    };
  },
  /** The same object while the size is unchanged (a snapshot must be stable). */
  getSnapshot(): WindowSize {
    if (sizeListeners.size > 0 && windowSize !== null) return windowSize;
    const now = readWindowSize();
    if (windowSize === null || now.width !== windowSize.width || now.height !== windowSize.height) windowSize = now;
    return windowSize;
  },
};

export function currentWorldTarget(): WorldTarget {
  const effective = appliedAppearanceStore.getState().effective;
  const size = windowSizeStore.getSnapshot();
  return normalizeWorldTarget({ look: effective.look, width: size.width, height: size.height, dpr: effective.dpr });
}

function deviceSize(target: WorldTarget): { w: number; h: number } {
  return { w: Math.round(target.width * target.dpr), h: Math.round(target.height * target.dpr) };
}

/**
 * The texture key of a place's world (`world`) or its glass copy
 * (`world-glass`, stored at 1/8 of the size its key names). A generated
 * place's key carries its pack's generator version (`ThemePack.artVersion`).
 */
export function worldKey(place: PlaceRef, target: WorldTarget, kind: "world" | "world-glass" = "world"): string {
  target = normalizeWorldTarget(target);
  const size = deviceSize(target);
  const version = place.kind === "generated" ? getThemePack(LOOKS[target.look].experience).artVersion : undefined;
  const id = version === undefined ? placeKey(place) : `${placeKey(place)}@${version}`;
  return textureKey({ look: target.look, kind, placeKey: id, width: size.w, height: size.h, dpr: target.dpr });
}

/** False once the look, pixel ratio or window size moved on: the bake's result is dropped. */
function stillCurrent(target: WorldTarget): boolean {
  const now = currentWorldTarget();
  return (
    now.look === target.look && now.dpr === target.dpr && now.width === target.width && now.height === target.height
  );
}

/** Renders a world bitmap, or null when the pack draws no worlds (the default kit). */
async function render(place: PlaceRef, target: WorldTarget): Promise<ImageBitmap | null> {
  const size = deviceSize(target);
  if (place.kind === "catalog") return catalogBitmap(place.id,target.look, size.w, size.h);
  const kit = (await loadPackKits(LOOKS[target.look].experience)).art;
  if (kit === DEFAULT_ART_KIT) return null;
  const svg = kit.renderPlace(derivePlace(place), target.look, { w: target.width, h: target.height });
  return rasterizeSvg(svg, size.w, size.h);
}

async function bakeGlass(place: PlaceRef, target: WorldTarget, key: string): Promise<void> {
  const clone = await textures.cloneForRenderer(key);
  if (clone === null) return;
  const size = deviceSize(target);
  const glass = await effects.bake(
    { kind: "blur", width: size.w, height: size.h, downscale: GLASS_DOWNSCALE, radius: GLASS_BLUR_PX, output: "reduced" },
    [clone],
  );
  if (stillCurrent(target)) textures.put(worldKey(place, target, "world-glass"), glass, { worldGroup: key });
  else glass.close();
}

async function bakeStored(place: PlaceRef, target: WorldTarget, key: string): Promise<string | null> {
  // A resident world writes the cache itself.
  if (textures.get(key) !== null || (await artCacheDb.get(key)) !== null) return key;
  const bitmap = await render(place, target);
  if (bitmap === null) return null;
  if (!stillCurrent(target)) {
    bitmap.close();
    return null;
  }
  await artCacheDb.put(key, await effects.encode(bitmap));
  return key;
}

async function bakeResident(place: PlaceRef, target: WorldTarget, key: string): Promise<string | null> {
  const glassKey = worldKey(place, target, "world-glass");
  const unpinWorld = textures.pin(key);
  const unpinGlass = textures.pin(glassKey);
  try {
    if (textures.get(key) === null) {
      const stored = await artCacheDb.get(key);
      let bitmap = stored === null ? null : await createImageBitmap(stored).catch(() => null);
      const fresh = bitmap === null;
      bitmap ??= await render(place, target);
      if (bitmap === null) return null;
      if (!stillCurrent(target)) {
        bitmap.close();
        return null;
      }
      textures.put(key, bitmap, { worldGroup: key });
      if (fresh) {
        const clone = await textures.cloneForRenderer(key);
        if (clone !== null) void effects.encode(clone).then((blob) => artCacheDb.put(key, blob), () => undefined);
      }
    }
    // The glass copy can be evicted on its own; it is rebuilt from the world on demand.
    if (textures.get(glassKey) === null) {
      await bakeGlass(place, target, key).catch(() => undefined);
    }
    return stillCurrent(target) ? key : null;
  } finally {
    unpinWorld();
    unpinGlass();
  }
}

const inFlight = new Map<string, Promise<string | null>>();

/**
 * Bakes one world for `target` unless it is already there; resolves with its
 * texture key, or null when no art exists or the target moved on.
 * Concurrent calls for one key and mode share one bake; a resident bake
 * waits for a stored one of the same key (and then decodes its WebP).
 */
export function bakeWorld(
  place: PlaceRef,
  target: WorldTarget = currentWorldTarget(),
  mode: WorldBakeMode = "resident",
): Promise<string | null> {
  target = normalizeWorldTarget(target);
  const key = worldKey(place, target);
  const flight = `${mode}|${key}`;
  const running = inFlight.get(flight);
  if (running !== undefined) return running;
  const other = inFlight.get(`${mode === "resident" ? "stored" : "resident"}|${key}`);
  const promise = Promise.resolve(other)
    .catch(() => null)
    .then(() => (mode === "resident" ? bakeResident(place, target, key) : bakeStored(place, target, key)))
    .then((result) => stillCurrent(target) ? result : null)
    .finally(() => inFlight.delete(flight));
  inFlight.set(flight, promise);
  return promise;
}

// ---------------------------------------------------------------------------
// The idle queue.

const pending = new Map<string, { place: PlaceRef; target: WorldTarget; mode: WorldBakeMode }>();
let scheduled = false;

/** One bake per idle callback, and only in a quiet app: no bake lands in the frames of a portal or a switch. */
function schedule(): void {
  if (scheduled || pending.size === 0) return;
  scheduled = true;
  requestQuietIdle(() => {
    scheduled = false;
    const next = pending.entries().next();
    if (next.done === true) return;
    const [key, item] = next.value;
    pending.delete(key);
    void bakeWorld(item.place, item.target, item.mode)
      .catch(() => null)
      .finally(schedule);
  });
}

/**
 * Queues idle bakes of the given places' worlds for `target` (the current
 * one by default): `stored` for every Space after startup, `resident` for a
 * world about to be shown. A place already queued for that key is kept once.
 */
export function queueWorldBakes(
  places: readonly PlaceRef[],
  target: WorldTarget = currentWorldTarget(),
  mode: WorldBakeMode = "stored",
): void {
  target = normalizeWorldTarget(target);
  for (const place of places) {
    const key = `${mode}|${worldKey(place, target)}`;
    if (!pending.has(key)) pending.set(key, { place, target, mode });
  }
  schedule();
}
