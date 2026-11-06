import { memoryScaledBudget } from "../../browser/deviceMemory";

/** Leased native bitmaps. Keys are transient caller identities, never stored formats. */
export interface BitmapLease {
  /** Readiness alone does not keep a fulfilled value alive after release. */
  readonly ready: Promise<ImageBitmap>;
  isActive(): boolean;
  /** Holds a separate owner through the whole callback, including its awaits. */
  borrow<T>(use: (bitmap: ImageBitmap) => T | Promise<T>): Promise<T>;
  release(): void;
}

export interface BitmapCacheOptions {
  maxEntries: number;
  budgetBytes: number;
}

export class InactiveBitmapLeaseError extends Error {
  constructor() {
    super("Bitmap lease is inactive");
    this.name = "InactiveBitmapLeaseError";
  }
}

interface Entry<Key> {
  key: Key;
  ready: Promise<ImageBitmap>;
  bitmap: ImageBitmap | null;
  users: number;
  retired: boolean;
  bytes: number;
}

/**
 * Soft bounds: active leases and started borrows cannot be closed to meet a
 * budget. All owned pixels, including retired generations, count until close.
 * Unleased pending work is retired immediately; late results close once.
 */
export function createArtworkBitmapCache<Key = string>(options: BitmapCacheOptions) {
  if (!Number.isSafeInteger(options.maxEntries) || options.maxEntries < 0 ||
      !Number.isSafeInteger(options.budgetBytes) || options.budgetBytes < 0) {
    throw new RangeError("Bitmap cache bounds must be non-negative safe integers");
  }
  const entries = new Map<Key, Entry<Key>>();
  const owned = new Set<Entry<Key>>();

  function bytes(): number {
    let total = 0;
    for (const entry of owned) total += entry.bytes;
    return total;
  }

  function forget(entry: Entry<Key>): void {
    if (entries.get(entry.key) === entry) entries.delete(entry.key);
  }

  function closeRetired(entry: Entry<Key>): void {
    if (!entry.retired || entry.users !== 0 || entry.bitmap === null) return;
    const bitmap = entry.bitmap;
    entry.bitmap = null;
    entry.bytes = 0;
    owned.delete(entry);
    bitmap.close();
  }

  function retire(entry: Entry<Key>): void {
    forget(entry);
    entry.retired = true;
    closeRetired(entry);
  }

  function touch(entry: Entry<Key>): void {
    if (entries.get(entry.key) !== entry) return;
    entries.delete(entry.key);
    entries.set(entry.key, entry);
  }

  function trim(): void {
    while (entries.size > options.maxEntries || bytes() > options.budgetBytes) {
      const candidate = [...entries.values()].find((entry) => entry.users === 0 && entry.bitmap !== null);
      if (candidate === undefined) break;
      retire(candidate);
    }
  }

  function leave(entry: Entry<Key>): void {
    entry.users -= 1;
    if (entry.users === 0 && entry.bitmap === null) retire(entry);
    closeRetired(entry);
    trim();
  }

  function acquire(key: Key, make: () => Promise<ImageBitmap>): BitmapLease {
    let entry = entries.get(key);
    if (entry === undefined) {
      // Starting the maker in a microtask also turns a synchronous throw into
      // the original rejected readiness promise shared by concurrent callers.
      const made = Promise.resolve().then(make);
      const created: Entry<Key> = {
        key, ready: made, bitmap: null, users: 0, retired: false, bytes: 0,
      };
      created.ready = made.then(
        (bitmap) => {
          created.bitmap = bitmap;
          created.bytes = bitmap.width * bitmap.height * 4;
          closeRetired(created);
          trim();
          return bitmap;
        },
        (error: unknown) => {
          forget(created);
          created.retired = true;
          owned.delete(created);
          throw error;
        },
      );
      // An abandoned handle need not consume readiness. Preserve rejection for
      // callers, while preventing an unhandled rejection in that abandoned case.
      void created.ready.catch(() => undefined);
      owned.add(created);
      entries.set(key, created);
      entry = created;
    }
    const held = entry;
    held.users += 1;
    touch(held);
    let active = true;
    return {
      ready: held.ready,
      isActive: () => active,
      async borrow<T>(use: (bitmap: ImageBitmap) => T | Promise<T>): Promise<T> {
        const bitmap = await held.ready;
        if (!active) throw new InactiveBitmapLeaseError();
        // No await between the activity check and the independent ownership
        // increment. Cleanup of the external handle cannot invalidate this use.
        held.users += 1;
        touch(held);
        try {
          return await use(bitmap);
        } finally {
          leave(held);
        }
      },
      release() {
        if (!active) return;
        active = false;
        leave(held);
      },
    };
  }

  async function withBitmap<T>(key: Key, make: () => Promise<ImageBitmap>, use: (bitmap: ImageBitmap) => T | Promise<T>) {
    const lease = acquire(key, make);
    try {
      return await lease.borrow(use);
    } finally {
      lease.release();
    }
  }

  return {
    acquire,
    withBitmap,
    bytes,
    size: () => entries.size,
    /** Retire existing generations; active users remain protected. */
    clear() {
      for (const entry of [...entries.values()]) retire(entry);
    },
  };
}

/**
 * Shared sized outputs only; full source masters have a separate zero-idle cache. Less on a device
 * that reports little memory; a hidden app keeps none it does not use.
 */
export const artworkBitmaps = createArtworkBitmapCache({
  maxEntries: 48, budgetBytes: memoryScaledBudget(8 * 1024 * 1024),
});

if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) artworkBitmaps.clear();
  });
}
