// The bitmap texture cache (design-system 5.3.4). Keys are
// `(look, kind, placeKey, width, height, dpr)`; the budget is 160 MB of
// decoded pixels, evicted least recently used (pinned textures stay). The
// cache keeps its bitmaps: a layer shows one by `draw()` into a 2D canvas or
// through a `bitmaprenderer` canvas fed with `cloneForRenderer()`, never by
// transferring the cached bitmap (`transferFromImageBitmap` and a worker
// transfer would detach it). On an experience switch every texture of
// another look is released.

import type { LookId } from "../../theme/experiences";
import type { TextureCache } from "../../theme/themePack";

declare module "../../theme/themePack" {
  interface TextureCache {
    /** The cached bitmap for drawing only (never transfer it), or null; marks it recently used. */
    get(key: string): ImageBitmap | null;
    /** Whether the texture is resident, without marking it recently used (for subscriptions and checks). */
    has(key: string): boolean;
    /**
     * Stores a bitmap the cache now owns. It closes it on eviction or
     * replacement; a replaced or released bitmap of a pinned key stays open
     * until the last unpin, so a holder can finish drawing it.
     */
    put(key: string, bitmap: ImageBitmap): void;
    release(key: string): void;
    /** Draws the texture into `ctx`, filling its canvas unless `rect` is given; false when missing. */
    draw(key: string, ctx: TextureDrawContext, rect?: TextureRect): boolean;
    /** A copy for a `bitmaprenderer` canvas or a worker transfer; null when missing. */
    cloneForRenderer(key: string): Promise<ImageBitmap | null>;
    /** Keeps the texture through eviction until the returned function runs (a portal in flight). */
    pin(key: string): () => void;
    /** Releases every texture of a look other than `look` (the experience switch). */
    releaseExcept(look: LookId): void;
    /** Resident decoded bytes. */
    bytes(): number;
    /** Called after every put and release; returns the unsubscribe function. */
    subscribe(listener: () => void): () => void;
  }
}

export type TextureDrawContext = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

export interface TextureRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface TextureKey {
  look: LookId;
  /** What the picture is: `world`, `world-glass`, `thumb`, a pack's own kinds. */
  kind: string;
  /** `placeKey()` of the place (`shared/ui/art/placeModel.ts`), or another stable id. */
  placeKey: string;
  width: number;
  height: number;
  dpr: number;
}

/** The cache key string; the look comes first so `releaseExcept` can match it. */
export function textureKey(key: TextureKey): string {
  return `${key.look}|${key.kind}|${key.placeKey}|${key.width}x${key.height}@${key.dpr}`;
}

function lookOfKey(key: string): string {
  return key.slice(0, key.indexOf("|"));
}

/** 160 MB at 150 % scaling (design-system 5.3.4). */
export const TEXTURE_BUDGET_BYTES = 160 * 1024 * 1024;

export interface TextureCacheOptions {
  budgetBytes?: number;
  /** Copies a bitmap (`createImageBitmap`); injected by tests. */
  clone?: (bitmap: ImageBitmap) => Promise<ImageBitmap>;
}

interface Entry {
  bitmap: ImageBitmap;
  bytes: number;
}

export function bitmapBytes(bitmap: { width: number; height: number }): number {
  return bitmap.width * bitmap.height * 4;
}

export function createTextureCache(options: TextureCacheOptions = {}): TextureCache {
  const budget = options.budgetBytes ?? TEXTURE_BUDGET_BYTES;
  const clone = options.clone ?? ((bitmap: ImageBitmap) => createImageBitmap(bitmap));
  // Map order is recency order: the first entry is the least recently used.
  const entries = new Map<string, Entry>();
  const pins = new Map<string, number>();
  /** Bitmaps replaced or released while their key was pinned: closed at the last unpin. */
  const retired = new Map<string, ImageBitmap[]>();
  const listeners = new Set<() => void>();
  let resident = 0;

  const pinned = (key: string) => (pins.get(key) ?? 0) > 0;

  const notify = () => {
    for (const listener of listeners) listener();
  };

  const drop = (key: string, entry: Entry) => {
    entries.delete(key);
    resident -= entry.bytes;
    if (pinned(key)) retired.set(key, [...(retired.get(key) ?? []), entry.bitmap]);
    else entry.bitmap.close();
  };

  const touch = (key: string, entry: Entry) => {
    entries.delete(key);
    entries.set(key, entry);
  };

  const evict = (keep: string) => {
    for (const [key, entry] of entries) {
      if (resident <= budget) return;
      if (key === keep || pinned(key)) continue;
      drop(key, entry);
    }
  };

  return {
    has(key) {
      return entries.has(key);
    },
    get(key) {
      const entry = entries.get(key);
      if (entry === undefined) return null;
      touch(key, entry);
      return entry.bitmap;
    },
    put(key, bitmap) {
      const previous = entries.get(key);
      if (previous !== undefined) {
        if (previous.bitmap === bitmap) {
          touch(key, previous);
          return;
        }
        drop(key, previous);
      }
      const entry: Entry = { bitmap, bytes: bitmapBytes(bitmap) };
      entries.set(key, entry);
      resident += entry.bytes;
      evict(key);
      notify();
    },
    release(key) {
      const entry = entries.get(key);
      if (entry === undefined) return;
      drop(key, entry);
      notify();
    },
    draw(key, ctx, rect) {
      const entry = entries.get(key);
      if (entry === undefined) return false;
      touch(key, entry);
      const box = rect ?? { x: 0, y: 0, w: ctx.canvas.width, h: ctx.canvas.height };
      ctx.drawImage(entry.bitmap, box.x, box.y, box.w, box.h);
      return true;
    },
    async cloneForRenderer(key) {
      const entry = entries.get(key);
      if (entry === undefined) return null;
      touch(key, entry);
      return clone(entry.bitmap);
    },
    pin(key) {
      pins.set(key, (pins.get(key) ?? 0) + 1);
      let released = false;
      return () => {
        if (released) return;
        released = true;
        const count = (pins.get(key) ?? 1) - 1;
        if (count > 0) {
          pins.set(key, count);
          return;
        }
        pins.delete(key);
        for (const bitmap of retired.get(key) ?? []) bitmap.close();
        retired.delete(key);
        evict("");
      };
    },
    releaseExcept(look) {
      let changed = false;
      for (const [key, entry] of entries) {
        if (lookOfKey(key) === look || pinned(key)) continue;
        drop(key, entry);
        changed = true;
      }
      if (changed) notify();
    },
    bytes: () => resident,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/** The app's one texture cache. */
export const textures: TextureCache = createTextureCache();
