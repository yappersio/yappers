export type ArtworkRasterSource = HTMLImageElement | ImageBitmap;

/** Ownership transfers to the decoder on load; direct callers release after their full use. */
export interface OwnedArtworkSource<Source extends ArtworkRasterSource> {
  readonly source: Source;
  release(): void;
}

export class InactiveArtworkSourceLeaseError extends Error {
  constructor() {
    super("Artwork source lease is inactive");
    this.name = "InactiveArtworkSourceLeaseError";
  }
}

export interface ArtworkSourceLease<Source extends ArtworkRasterSource = ImageBitmap> {
  /** Fulfilled readiness is not a lifetime guarantee after release. */
  readonly ready: Promise<Source>;
  isActive(): boolean;
  borrow<T>(use: (source: Source) => T | Promise<T>): Promise<T>;
  release(): void;
}

interface Entry<Key, Source extends ArtworkRasterSource> {
  key: Key;
  ready: Promise<Source>;
  owner: OwnedArtworkSource<Source> | null;
  users: number;
  retired: boolean;
  bytes: number;
}

/** Soft idle bounds never invalidate active leases or started asynchronous borrows. */
export function createArtworkDecoder<Key, Source extends ArtworkRasterSource = ImageBitmap>(
  load: (key: Key) => Promise<Source | OwnedArtworkSource<Source>>,
  options = { maxEntries: 0, budgetBytes: 0 },
) {
  if (!Number.isSafeInteger(options.maxEntries) || options.maxEntries < 0 ||
      !Number.isSafeInteger(options.budgetBytes) || options.budgetBytes < 0) {
    throw new RangeError("Source cache bounds must be non-negative safe integers");
  }
  const entries = new Map<Key, Entry<Key, Source>>();
  const owned = new Set<Entry<Key, Source>>();
  const bytes = () => [...owned].reduce((total, entry) => total + entry.bytes, 0);
  function touch(entry: Entry<Key, Source>) {
    if (entries.get(entry.key) !== entry) return;
    entries.delete(entry.key);
    entries.set(entry.key, entry);
  }
  function retire(entry: Entry<Key, Source>) {
    if (entries.get(entry.key) === entry) entries.delete(entry.key);
    entry.retired = true;
    if (entry.users !== 0 || entry.owner === null) return;
    const owner = entry.owner;
    entry.owner = null;
    entry.bytes = 0;
    owned.delete(entry);
    owner.release();
  }
  function trim() {
    while (entries.size > options.maxEntries || bytes() > options.budgetBytes) {
      const idle = [...entries.values()].find(entry => entry.users === 0 && entry.owner !== null);
      if (idle === undefined) break;
      retire(idle);
    }
  }
  function leave(entry: Entry<Key, Source>) {
    entry.users -= 1;
    if (entry.users === 0 && (entry.owner === null || entry.retired)) retire(entry);
    trim();
  }
  function isOwned(value: Source | OwnedArtworkSource<Source>): value is OwnedArtworkSource<Source> {
    return "source" in value && "release" in value && typeof value.release === "function";
  }
  function own(loaded: Source | OwnedArtworkSource<Source>): OwnedArtworkSource<Source> {
    if (isOwned(loaded)) return loaded;
    let active = true;
    return {
      source: loaded,
      release() {
        if (!active) return;
        active = false;
        if ("close" in loaded) loaded.close();
        else loaded.src = "";
      },
    };
  }
  function acquire(key: Key): ArtworkSourceLease<Source> {
    let entry = entries.get(key);
    if (entry === undefined) {
      const made = Promise.resolve().then(() => load(key));
      const fresh: Entry<Key, Source> = {
        key, owner: null, users: 0, retired: false, bytes: 0,
        ready: made.then((loaded) => {
          const owner = own(loaded);
          fresh.owner = owner;
          const source = owner.source;
          fresh.bytes = "naturalWidth" in source
            ? source.naturalWidth * source.naturalHeight * 4 : source.width * source.height * 4;
          if (fresh.retired && fresh.users === 0) retire(fresh);
          trim();
          return owner.source;
        }, (error: unknown) => {
          if (entries.get(key) === fresh) entries.delete(key);
          fresh.retired = true;
          owned.delete(fresh);
          throw error;
        }),
      };
      void fresh.ready.catch(() => undefined);
      entries.set(key, fresh);
      owned.add(fresh);
      entry = fresh;
    }
    const held = entry;
    held.users += 1;
    touch(held);
    let active = true;
    return {
      ready: held.ready,
      isActive: () => active,
      async borrow<T>(use: (source: Source) => T | Promise<T>): Promise<T> {
        const source = await held.ready;
        if (!active) throw new InactiveArtworkSourceLeaseError();
        held.users += 1;
        touch(held);
        try { return await use(source); }
        finally { leave(held); }
      },
      release() {
        if (!active) return;
        active = false;
        leave(held);
      },
    };
  }
  return {
    acquire,
    bytes,
    size: () => entries.size,
    clear() { for (const entry of [...entries.values()]) retire(entry); },
    async withArtwork<T>(key: Key, use: (source: Source) => T | Promise<T>): Promise<T> {
      const lease = acquire(key);
      try { return await lease.borrow(use); }
      finally { lease.release(); }
    },
  };
}

/** Native CSP uses Image.src; keep one HTML decode through all asynchronous source uses. */
export async function decodeArtworkSource(url: string): Promise<OwnedArtworkSource<HTMLImageElement>> {
  const image = new Image();
  image.decoding = "async";
  image.src = url;
  try {
    await image.decode();
    let active = true;
    return {
      source: image,
      release() {
        if (!active) return;
        active = false;
        // An absent src keeps Blink's viewport listener alive; an empty src cancels it.
        image.src = "";
      },
    };
  } catch (error) {
    image.src = "";
    throw error;
  }
}

/** One URL-keyed HTML source pool shared by all packs and the catalog adapter. */
export const artworkSources = createArtworkDecoder(decodeArtworkSource, {
  maxEntries: 2,
  budgetBytes: 40 * 1024 * 1024,
});
