// World bakes (design-system 5.3.4, 11.6). A world that is shown (the current
// place, a portal destination) is baked into the texture cache, for the active
// look, window size and device pixel ratio: the catalog image cover-cropped
// around its focal point and softened once at decode (Pixel's set stays
// crisp), with its blurred glass copy (T2) at 1/8 size, rebuilt when it was
// evicted. The decode, crop, resize and blur run in the effects worker; the
// main thread only queues them (0.0.1 test #54). A baked world is also written
// to `hub-art-cache` when the worker can encode WebP, so a later bake decodes
// that instead of the full image; an engine that would write PNG (WebKit)
// keeps no copy, since decoding the large PNG costs more than the bake. Every bake carries its target
// (look, size, pixel ratio) in its key, concurrent bakes of one key share one
// promise, a bake whose target is no longer current is dropped, and the idle
// queue schedules nothing when it is empty. The glass copy is the blur only:
// the material grade and luminance clamp of T2 are the pack's, applied where
// it draws the copy.

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../theme/applyAppearance";
import type { LookId } from "../../theme/experiences";
import { catalogBitmap } from "../art/catalogImages";
import { SOFTEN_CSS_PX } from "../art/catalogModel";
import { placeKey } from "../art/placeModel";
import { requestQuietIdle } from "./appQuiet";
import { artCacheDb } from "./artCacheDb";
import { effects } from "./effectsClient";
import { followSurfaceVisibility } from "./surfaceVisibility";
import { textureKey, textures } from "./textureCache";

/** The blurred glass copy: downscale to 1/8 and blur 3 px; stored at that size and drawn scaled up (T1, T2). */
const GLASS_DOWNSCALE = 8;
const GLASS_BLUR_PX = 3;
/**
 * A bake starts only in an idle slice with this much time left: its main-thread part (the cache
 * read, the texture store, the hand-offs to the worker) fits, and a busy frame waits for a calmer
 * one instead.
 */
const MIN_IDLE_MS = 4;
/** A world waits at most this long for such a slice. */
const IDLE_TIMEOUT_MS = 2_000;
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

let stopVisibility: (() => void) | undefined;

function refreshSize(): void {
  const next = readWindowSize();
  if (document.hidden || next.width < 1 || next.height < 1) return;
  if (windowSize !== null && next.width === windowSize.width && next.height === windowSize.height) return;
  windowSize = next;
  for (const listener of sizeListeners) listener();
}

function onResize(): void {
  window.clearTimeout(settleTimer);
  settleTimer = window.setTimeout(refreshSize, RESIZE_SETTLE_MS);
}

/** The window size for `useSyncExternalStore`; the resize listener exists only while subscribed. */
export const windowSizeStore = {
  subscribe(listener: () => void): () => void {
    if (sizeListeners.size === 0) {
      window.addEventListener("resize", onResize);
      stopVisibility = followSurfaceVisibility(refreshSize);
    }
    sizeListeners.add(listener);
    return () => {
      sizeListeners.delete(listener);
      if (sizeListeners.size > 0) return;
      stopVisibility?.();
      stopVisibility = undefined;
      window.removeEventListener("resize", onResize);
      window.clearTimeout(settleTimer);
    };
  },
  /** The same object while the size is unchanged (a snapshot must be stable). */
  getSnapshot(): WindowSize {
    if (sizeListeners.size > 0 && windowSize !== null) return windowSize;
    const now = readWindowSize();
    if (windowSize && (now.width < 1 || now.height < 1)) return windowSize;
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
 * (`world-glass`, stored at 1/8 of the size its key names).
 */
export function worldKey(place: PlaceRef, target: WorldTarget, kind: "world" | "world-glass" = "world"): string {
  target = normalizeWorldTarget(target);
  const size = deviceSize(target);
  return textureKey({ look: target.look, kind, placeKey: placeKey(place), width: size.w, height: size.h, dpr: target.dpr });
}

/** False once the look, pixel ratio or window size moved on: the bake's result is dropped. */
function stillCurrent(target: WorldTarget): boolean {
  const now = currentWorldTarget();
  return (
    now.look === target.look && now.dpr === target.dpr && now.width === target.width && now.height === target.height
  );
}

/** Renders a world bitmap: the catalog image cover-cropped to the window, softened once here. */
function render(place: PlaceRef, target: WorldTarget): Promise<ImageBitmap> {
  const size = deviceSize(target);
  return catalogBitmap(place.id, size.w, size.h, SOFTEN_CSS_PX * target.dpr);
}

/** A stored world, decoded in the effects worker where there is one. */
async function decodeStored(stored: Blob, target: WorldTarget): Promise<ImageBitmap> {
  if (!(await effects.supported())) return createImageBitmap(stored);
  const size = deviceSize(target);
  return effects.decode({ source: stored, width: size.w, height: size.h, soften: 0 });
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

async function bakeResident(place: PlaceRef, target: WorldTarget, key: string): Promise<string | null> {
  const glassKey = worldKey(place, target, "world-glass");
  const unpinWorld = textures.pin(key);
  const unpinGlass = textures.pin(glassKey);
  try {
    if (textures.get(key) === null) {
      const stored = await artCacheDb.get(key);
      const decoded = stored === null ? null : await decodeStored(stored, target).catch(() => null);
      const fresh = decoded === null;
      const bitmap = decoded ?? await render(place, target);
      if (!stillCurrent(target)) {
        bitmap.close();
        return null;
      }
      textures.put(key, bitmap, { worldGroup: key });
      if (fresh && await effects.supported()) {
        const clone = await textures.cloneForRenderer(key);
        if (clone !== null) {
          void effects.encode(clone).then(
            (blob) => (blob.type === "image/webp" ? artCacheDb.put(key, blob) : undefined),
            () => undefined,
          );
        }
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
 * Bakes one world for `target` into the texture cache unless it is already
 * there; resolves with its texture key, or null when the bake failed or the
 * target moved on. Concurrent calls for one key share one bake.
 */
export function bakeWorld(place: PlaceRef, target: WorldTarget = currentWorldTarget()): Promise<string | null> {
  target = normalizeWorldTarget(target);
  const key = worldKey(place, target);
  const running = inFlight.get(key);
  if (running !== undefined) return running;
  const promise = bakeResident(place, target, key)
    .then((result) => stillCurrent(target) ? result : null)
    .finally(() => inFlight.delete(key));
  inFlight.set(key, promise);
  return promise;
}

// ---------------------------------------------------------------------------
// The idle queue.

const pending = new Map<string, { place: PlaceRef; target: WorldTarget }>();
let scheduled = false;

/**
 * One bake per idle slice with time left, and only in a quiet app: no bake lands in the frames of
 * a portal or a switch.
 */
function schedule(): void {
  if (scheduled || pending.size === 0) return;
  scheduled = true;
  requestQuietIdle((deadline) => {
    scheduled = false;
    if (deadline.timeRemaining() < MIN_IDLE_MS && !deadline.didTimeout) {
      schedule();
      return;
    }
    const next = pending.entries().next();
    if (next.done === true) return;
    const [key, item] = next.value;
    pending.delete(key);
    void bakeWorld(item.place, item.target)
      .catch(() => null)
      .finally(schedule);
  }, { timeout: IDLE_TIMEOUT_MS });
}

/**
 * Queues idle bakes of the given places' worlds for `target` (the current
 * one by default): a world about to be shown. A place already queued for
 * that key is kept once.
 */
export function queueWorldBakes(places: readonly PlaceRef[], target: WorldTarget = currentWorldTarget()): void {
  target = normalizeWorldTarget(target);
  for (const place of places) {
    const key = worldKey(place, target);
    if (!pending.has(key)) pending.set(key, { place, target });
  }
  schedule();
}
