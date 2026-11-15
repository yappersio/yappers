// The persistent art cache (design-system 5.3.4): sized artwork variants and
// baked place bitmaps as WebP blobs in the open account's IndexedDB database
// `hub-art-cache@<slot>`, capped at 96 MB and evicted least recently
// used, so the large artworks decode at full size once per install and
// device pixel ratio, not once per launch. Every call fails soft: without
// IndexedDB (or on any error) the cache is simply empty.

import { ART_CACHE_DATABASE, openAccountDatabase } from "../../storage/scopedStorage";

const DB_VERSION = 1;
const STORE = "art";
const BY_USE = "used";

/** 96 MB (design-system 5.3.4). */
export const ART_CACHE_CAP_BYTES = 96 * 1024 * 1024;

interface Row {
  key: string;
  blob: Blob;
  size: number;
  /** Last use, for least-recently-used eviction. */
  used: number;
}

export interface ArtCacheDb {
  get(key: string): Promise<Blob | null>;
  put(key: string, blob: Blob): Promise<void>;
  delete(key: string): Promise<void>;
}

function request<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("indexedDB request failed"));
  });
}

function done(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error("indexedDB transaction aborted"));
    tx.onerror = () => reject(tx.error ?? new Error("indexedDB transaction failed"));
  });
}

export function createArtCacheDb(
  openDatabase: (version: number) => IDBOpenDBRequest | null,
  capBytes = ART_CACHE_CAP_BYTES,
): ArtCacheDb {
  let opening: Promise<IDBDatabase | null> | null = null;
  let clock = 0;

  const open = (): Promise<IDBDatabase | null> => {
    opening ??= new Promise((resolve) => {
      try {
        const req = openDatabase(DB_VERSION);
        if (req === null) {
          resolve(null);
          return;
        }
        req.onupgradeneeded = () => {
          const store = req.result.createObjectStore(STORE, { keyPath: "key" });
          store.createIndex(BY_USE, "used");
        };
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => resolve(null);
        req.onblocked = () => resolve(null);
      } catch {
        resolve(null);
      }
    });
    return opening;
  };

  /** A use stamp that always increases, even when two calls share a millisecond. */
  const stamp = () => {
    clock = Math.max(clock + 1, Date.now());
    return clock;
  };

  const evict = async (db: IDBDatabase) => {
    const tx = db.transaction(STORE, "readwrite");
    const store = tx.objectStore(STORE);
    const rows = (await request(store.index(BY_USE).getAll())) as Row[];
    let total = rows.reduce((sum, row) => sum + row.size, 0);
    for (const row of rows) {
      if (total <= capBytes) break;
      store.delete(row.key);
      total -= row.size;
    }
    await done(tx);
  };

  return {
    async get(key) {
      try {
        const db = await open();
        if (db === null) return null;
        const tx = db.transaction(STORE, "readwrite");
        const store = tx.objectStore(STORE);
        const row = (await request(store.get(key))) as Row | undefined;
        if (row !== undefined) store.put({ ...row, used: stamp() });
        await done(tx);
        return row?.blob ?? null;
      } catch {
        return null;
      }
    },
    async put(key, blob) {
      try {
        const db = await open();
        if (db === null) return;
        const tx = db.transaction(STORE, "readwrite");
        const row: Row = { key, blob, size: blob.size, used: stamp() };
        tx.objectStore(STORE).put(row);
        await done(tx);
        await evict(db);
      } catch {
        // A full or unavailable cache only costs a re-bake next launch.
      }
    },
    async delete(key) {
      try {
        const db = await open();
        if (db === null) return;
        const tx = db.transaction(STORE, "readwrite");
        tx.objectStore(STORE).delete(key);
        await done(tx);
      } catch {
        // Nothing to undo.
      }
    },
  };
}

/** The app's persistent art cache. */
export const artCacheDb: ArtCacheDb = createArtCacheDb((version) =>
  openAccountDatabase(ART_CACHE_DATABASE, version),
);
