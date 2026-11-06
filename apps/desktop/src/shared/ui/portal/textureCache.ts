// The bitmap texture cache (design-system 5.3.4). Keys are
// `(look, kind, placeKey, width, height, dpr)`; owned decoded pixels have a
// 64 MiB desktop / 32 MiB mobile budget, less on a device that reports little
// memory, and are trimmed to a quarter of it when the app is hidden. Pinned
// textures stay, and full
// worlds plus their derived copies share an explicit two-group LRU. The
// cache keeps its bitmaps: a layer shows one by `draw()` into a 2D canvas or
// through a `bitmaprenderer` canvas fed with `cloneForRenderer()`, never by
// transferring the cached bitmap (`transferFromImageBitmap` and a worker
// transfer would detach it). On an experience switch every texture of
// another look is released once its holders finish.

import { deviceMemory, memoryScaledBudget } from "../../browser/deviceMemory";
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
     * replacement; a replaced or released bitmap of a pinned key/group stays open
     * until the last unpin, so a holder can finish drawing it.
     */
    put(key: string, bitmap: ImageBitmap, metadata?: TextureMetadata): void;
    release(key: string): void;
    /** Draws the texture into `ctx`, filling its canvas unless `rect` is given; false when missing. */
    draw(key: string, ctx: TextureDrawContext, rect?: TextureRect): boolean;
    /** A copy for a `bitmaprenderer` canvas or a worker transfer; null when missing. */
    cloneForRenderer(key: string): Promise<ImageBitmap | null>;
    /** Keeps the texture through eviction until the returned function runs (a portal in flight). */
    pin(key: string): () => void;
    /** Releases every texture of a look other than `look` (the experience switch). */
    releaseExcept(look: LookId): void;
    /** Evicts the least recently used unpinned textures down to `bytes` (the app hidden). */
    trim(bytes: number): void;
    /** Owned decoded bytes, including originals retired under active pins. */
    bytes(): number;
    /** Called on put/release and final deferred disposal; returns the unsubscribe function. */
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

export type TexturePlatform = "desktop" | "mobile";

export const TEXTURE_BUDGET_BYTES = 64 * 1024 * 1024;
export const MOBILE_TEXTURE_BUDGET_BYTES = 32 * 1024 * 1024;
const WORLD_GROUP_LIMIT = 2;
/** The share of its budget the cache keeps while the app is hidden. */
const HIDDEN_BUDGET_SHARE = 0.25;

/** The platform's budget, scaled down where the device reports little memory (`deviceMemory`). */
export function textureBudgetForPlatform(platform: TexturePlatform, memory: number | null = null): number {
  return memoryScaledBudget(platform === "mobile" ? MOBILE_TEXTURE_BUDGET_BYTES : TEXTURE_BUDGET_BYTES, memory);
}

/** Platform evidence only; window size and pointer capability are not a device classification. */
export function texturePlatformForAgent(agent?: { userAgent?: string; userAgentData?: { mobile?: boolean } }): TexturePlatform {
  return agent?.userAgentData?.mobile === true || /Android|iPhone|iPad|iPod/iu.test(agent?.userAgent ?? "")
    ? "mobile"
    : "desktop";
}

/** Transient ownership metadata; texture keys and stored art records remain opaque and unchanged. */
export interface TextureMetadata {
  worldGroup?: string;
}

export interface TextureCacheOptions {
  budgetBytes?: number;
  platform?: TexturePlatform;
  /** The device's memory in GiB (`navigator.deviceMemory`), when it reports one. */
  memory?: number | null;
  /** Copies a bitmap (`createImageBitmap`); injected by tests. */
  clone?: (bitmap: ImageBitmap) => Promise<ImageBitmap>;
}

interface Entry {
  bitmap: ImageBitmap;
  bytes: number;
  worldGroup?: string;
  releaseAfterPins: boolean;
}

export function bitmapBytes(bitmap: { width: number; height: number }): number {
  return bitmap.width * bitmap.height * 4;
}

export function createTextureCache(options: TextureCacheOptions = {}): TextureCache {
  const budget = options.budgetBytes ?? textureBudgetForPlatform(options.platform ?? "desktop", options.memory);
  const clone = options.clone ?? ((bitmap: ImageBitmap) => createImageBitmap(bitmap));
  // Map order is recency order: the first entry is the least recently used.
  const entries = new Map<string, Entry>();
  const pins = new Map<string, number>();
  /** Replaced/released originals still owned until their key/group's last pin leaves. */
  const retired = new Map<string, Entry[]>();
  // Group order follows actual use, not the order of individual world/glass insertions.
  const groups = new Map<string, Set<string>>();
  const listeners = new Set<() => void>();
  let owned = 0;

  const pinned = (key: string) => (pins.get(key) ?? 0) > 0;
  const groupPinned = (group: string) => {
    for (const key of groups.get(group) ?? []) if (pinned(key)) return true;
    for (const [key, originals] of retired) {
      if (pinned(key) && originals.some((entry) => entry.worldGroup === group)) return true;
    }
    return false;
  };
  const protectedEntry = (key: string, entry: Entry) => pinned(key) ||
    (entry.worldGroup !== undefined && groupPinned(entry.worldGroup));

  const notify = () => {
    for (const listener of listeners) listener();
  };

  const close = (entry: Entry) => {
    entry.bitmap.close();
    owned -= entry.bytes;
  };

  const removeGroupMember = (key: string, entry: Entry) => {
    if (entry.worldGroup === undefined) return;
    const members = groups.get(entry.worldGroup);
    members?.delete(key);
    if (members?.size === 0) groups.delete(entry.worldGroup);
  };

  const touchGroup = (key: string, entry: Entry) => {
    if (entry.worldGroup === undefined) return;
    const members = groups.get(entry.worldGroup) ?? new Set<string>();
    members.add(key);
    groups.delete(entry.worldGroup);
    groups.set(entry.worldGroup, members);
  };

  const drop = (key: string, entry: Entry) => {
    const held = protectedEntry(key, entry);
    entries.delete(key);
    removeGroupMember(key, entry);
    if (held) retired.set(key, [...(retired.get(key) ?? []), entry]);
    else close(entry);
  };

  const touch = (key: string, entry: Entry) => {
    entries.delete(key);
    entries.set(key, entry);
    touchGroup(key, entry);
  };

  const dropGroup = (group: string) => {
    for (const key of [...(groups.get(group) ?? [])]) {
      const entry = entries.get(key);
      if (entry !== undefined) drop(key, entry);
    }
  };

  const evict = (keep: string, limit = budget) => {
    const keepGroup = entries.get(keep)?.worldGroup;
    for (const group of groups.keys()) {
      if (groups.size <= WORLD_GROUP_LIMIT) break;
      if (group === keepGroup || groupPinned(group)) continue;
      dropGroup(group);
    }
    for (const [key, entry] of entries) {
      if (owned <= limit) return;
      if (key === keep || protectedEntry(key, entry)) continue;
      if (entry.worldGroup === undefined) drop(key, entry);
      else if (entry.worldGroup !== keepGroup) dropGroup(entry.worldGroup);
    }
  };

  const pin = (key: string) => {
    // Missing-key pins are intentional: producers/consumers can reserve ownership before put.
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
      const beforeBytes = owned;
      const beforeCount = entries.size;
      for (const [retiredKey, originals] of retired) {
        const held: Entry[] = [];
        for (const entry of originals) {
          if (protectedEntry(retiredKey, entry)) held.push(entry);
          else close(entry);
        }
        if (held.length > 0) retired.set(retiredKey, held);
        else retired.delete(retiredKey);
      }
      for (const [entryKey, entry] of entries) {
        if (entry.releaseAfterPins && !protectedEntry(entryKey, entry)) drop(entryKey, entry);
      }
      evict("");
      if (owned !== beforeBytes || entries.size !== beforeCount) notify();
    };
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
    put(key, bitmap, metadata) {
      const previous = entries.get(key);
      if (previous !== undefined) {
        if (previous.bitmap === bitmap) {
          const beforeBytes = owned;
          const beforeCount = entries.size;
          if (metadata !== undefined && metadata.worldGroup !== previous.worldGroup) {
            removeGroupMember(key, previous);
            previous.worldGroup = metadata.worldGroup;
          }
          touch(key, previous);
          evict(key);
          if (owned !== beforeBytes || entries.size !== beforeCount) notify();
          return;
        }
        drop(key, previous);
      }
      const entry: Entry = {
        bitmap,
        bytes: bitmapBytes(bitmap),
        worldGroup: metadata === undefined ? previous?.worldGroup : metadata.worldGroup,
        releaseAfterPins: previous?.releaseAfterPins ?? false,
      };
      entries.set(key, entry);
      touchGroup(key, entry);
      owned += entry.bytes;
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
      const unpin = pin(key);
      try {
        return await clone(entry.bitmap);
      } finally {
        unpin();
      }
    },
    pin,
    releaseExcept(look) {
      let changed = false;
      for (const [key, entry] of entries) {
        entry.releaseAfterPins = lookOfKey(key) !== look;
        if (!entry.releaseAfterPins || protectedEntry(key, entry)) continue;
        drop(key, entry);
        changed = true;
      }
      if (changed) notify();
    },
    trim(bytes) {
      const beforeBytes = owned;
      evict("", bytes);
      if (owned !== beforeBytes) notify();
    },
    bytes: () => owned,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

const appPlatform = texturePlatformForAgent(typeof navigator === "undefined" ? undefined : navigator);
const appBudget = textureBudgetForPlatform(appPlatform, deviceMemory());

/** The app's one texture cache. */
export const textures: TextureCache = createTextureCache({ budgetBytes: appBudget });

// A hidden app keeps only its most recent textures: the system may reclaim a background webview's
// memory, and what is gone is baked again on the way back.
if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) textures.trim(appBudget * HIDDEN_BUDGET_SHARE);
  });
}
