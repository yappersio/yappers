// A shared, cached loader for pictures the backend holds (test round 1, T9): a person's profile
// photo, a Space's image. One entry per subject (an account, a Space), however many places show
// it; each entry holds the `blob:` URL of its newest version and is loaded at most once per version.
//
//   - A caller `retain`s an entry at a version (a profile revision, an avatar operation id) and
//     releases it when it stops showing it. A new version loads in the background while the old
//     picture stays on screen, so a rename or a new photo never flashes initials.
//   - A load that fails is retried after growing delays for as long as something shows the entry,
//     and again whenever something new starts showing it, so one lost fetch never leaves a
//     picture out until its version changes.
//   - An entry nothing shows is dropped after a while and its URL revoked; a replaced URL is
//     revoked after a short grace, when the views have taken the new one. A load in flight that a
//     newer version overtook is ignored.
//   - At most a few loads run at once, so opening a member list of hundreds asks the backend for
//     photos a few at a time.

/** A loaded picture: its bytes and its media type. */
export interface LoadedImage {
  bytes: BlobPart;
  mediaType: string;
}

export type ImageStatus =
  /** Nothing is loaded and nothing is loading (an unknown entry). */
  | "idle"
  | "loading"
  | "ready"
  /** The subject has no picture at this version. */
  | "none"
  /** The last load failed; a retry may be waiting. */
  | "failed";

/** What a view of an entry shows. The object changes only when the status or the URL does. */
export interface ImageSnapshot {
  status: ImageStatus;
  /** The `blob:` URL of the newest ready picture: kept while a newer version loads or fails; null when there is none. */
  url: string | null;
}

export interface ImageLoaderDeps<Args> {
  /** Loads the picture of `args`; null when there is none. Rejects when it could not be loaded. */
  load(args: Args): Promise<LoadedImage | null>;
  createObjectUrl(blob: Blob): string;
  revokeObjectUrl(url: string): void;
}

export interface ImageLoaderOptions {
  /** Loads running at once. */
  concurrency: number;
  /** The delays before each retry of a failed load, in order; after the last, the entry waits for a new caller. */
  retryDelaysMs: readonly number[];
  /** How long an entry nothing retains stays cached. */
  idleMs: number;
  /** How long a replaced URL stays valid, for views that have not switched yet. */
  revokeGraceMs: number;
  /** Entries kept; unretained ones beyond it are dropped at once. */
  maxEntries: number;
  /** Approximate retained image bytes; unretained entries over it are dropped (oldest first). */
  maxBytes: number;
}

export const DEFAULT_IMAGE_LOADER_OPTIONS: ImageLoaderOptions = {
  concurrency: 4,
  retryDelaysMs: [1_000, 3_000, 8_000, 20_000, 30_000, 30_000, 30_000, 30_000],
  idleMs: 60_000,
  revokeGraceMs: 2_000,
  maxEntries: 512,
  maxBytes: 32 * 1024 * 1024,
};

function loadedBytes(bytes: BlobPart): number {
  if (typeof bytes === "string") return bytes.length * 2;
  if (bytes instanceof ArrayBuffer) return bytes.byteLength;
  if (ArrayBuffer.isView(bytes)) return bytes.byteLength;
  if (typeof Blob !== "undefined" && bytes instanceof Blob) return bytes.size;
  return 0;
}

export interface ImageLoader<Args> {
  /**
   * Shows entry `id` at `version` with `args` (what `load` needs). Starts a load when the entry is
   * new, its version is, or its last load failed for good; returns the release.
   */
  retain(id: string, version: string, args: Args): () => void;
  snapshot(id: string): ImageSnapshot;
  /** Calls `listener` whenever entry `id`'s snapshot changes; it may be called before the entry exists. */
  subscribe(id: string, listener: () => void): () => void;
  /** Drops every entry and revokes every URL (the account changed). */
  clear(): void;
  /** Retries this subject after its bytes become available, even at the same version. */
  invalidate(id: string): void;
  /** Repairs missed availability events without reloading already-ready pictures. */
  retryPending(): void;
  /** How many entries are cached. */
  size(): number;
}

export const IDLE_SNAPSHOT: ImageSnapshot = { status: "idle", url: null };

interface Entry<Args> {
  id: string;
  version: string;
  args: Args;
  refs: number;
  /** Failed loads of the current version so far. */
  failures: number;
  stale: boolean;
  /** Bumped by every load and by every drop: a finished load that is no longer current is ignored. */
  generation: number;
  /** The entry waits in the queue for a free slot. */
  pending: boolean;
  snapshot: ImageSnapshot;
  /** Approximate bytes retained by the current ready picture. */
  bytes: number;
  retryTimer: unknown;
  idleTimer: unknown;
}

export function createImageLoader<Args>(
  deps: ImageLoaderDeps<Args>,
  options: ImageLoaderOptions = DEFAULT_IMAGE_LOADER_OPTIONS,
  timers: { set(run: () => void, ms: number): unknown; clear(handle: unknown): void } = {
    set: (run, ms) => setTimeout(run, ms),
    clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  },
): ImageLoader<Args> {
  const entries = new Map<string, Entry<Args>>();
  const listeners = new Map<string, Set<() => void>>();
  const waiting: Entry<Args>[] = [];
  let running = 0;
  let totalBytes = 0;

  function notify(id: string): void {
    for (const listener of [...(listeners.get(id) ?? [])]) listener();
  }

  function publish(entry: Entry<Args>, status: ImageStatus, url: string | null): void {
    if (entry.snapshot.status === status && entry.snapshot.url === url) return;
    entry.snapshot = { status, url };
    notify(entry.id);
  }

  /** Revokes `url` once the views have switched away from it. */
  function revokeLater(url: string | null): void {
    if (url === null) return;
    timers.set(() => deps.revokeObjectUrl(url), options.revokeGraceMs);
  }

  function cancelTimers(entry: Entry<Args>): void {
    if (entry.retryTimer !== null) timers.clear(entry.retryTimer);
    if (entry.idleTimer !== null) timers.clear(entry.idleTimer);
    entry.retryTimer = null;
    entry.idleTimer = null;
  }

  function drop(entry: Entry<Args>): void {
    cancelTimers(entry);
    entry.generation += 1;
    entries.delete(entry.id);
    if (entry.pending) waiting.splice(waiting.indexOf(entry), 1);
    entry.pending = false;
    if (entry.snapshot.url !== null) deps.revokeObjectUrl(entry.snapshot.url);
    totalBytes -= entry.bytes;
    entry.bytes = 0;
    entry.snapshot = IDLE_SNAPSHOT;
    notify(entry.id);
  }

  function touch(entry: Entry<Args>): void {
    if (entries.get(entry.id) !== entry) return;
    entries.delete(entry.id);
    entries.set(entry.id, entry);
  }

  function pump(): void {
    while (running < options.concurrency) {
      const entry = waiting.shift();
      if (entry === undefined) return;
      entry.pending = false;
      void run(entry);
    }
  }

  function enqueue(entry: Entry<Args>): void {
    entry.stale = false;
    if (entry.retryTimer !== null) {
      timers.clear(entry.retryTimer);
      entry.retryTimer = null;
    }
    entry.generation += 1;
    if (!entry.pending) {
      entry.pending = true;
      waiting.push(entry);
    }
    publish(entry, "loading", entry.snapshot.url);
    pump();
  }

  async function run(entry: Entry<Args>): Promise<void> {
    running += 1;
    const generation = entry.generation;
    let loaded: LoadedImage | null = null;
    let failed = false;
    try {
      loaded = await deps.load(entry.args);
    } catch {
      failed = true;
    }
    running -= 1;
    if (entry.generation !== generation) {
      // A newer version, or a drop, overtook this load; a newer version queued its own.
      pump();
      return;
    }
    if (failed) {
      entry.failures += 1;
      publish(entry, "failed", entry.snapshot.url);
      const delay = options.retryDelaysMs[entry.failures - 1];
      if (delay !== undefined && entry.refs > 0) {
        entry.retryTimer = timers.set(() => {
          entry.retryTimer = null;
          if (entry.refs > 0 && entries.get(entry.id) === entry) enqueue(entry);
        }, delay);
      }
    } else if (loaded === null) {
      revokeLater(entry.snapshot.url);
      totalBytes -= entry.bytes;
      entry.bytes = 0;
      publish(entry, "none", null);
    } else {
      const previous = entry.snapshot.url;
      totalBytes -= entry.bytes;
      entry.bytes = loadedBytes(loaded.bytes);
      totalBytes += entry.bytes;
      publish(entry, "ready", deps.createObjectUrl(new Blob([loaded.bytes], { type: loaded.mediaType })));
      revokeLater(previous);
    }
    evictIdle();
    pump();
  }

  function evictIdle(extraEntries = 0, extraBytes = 0): void {
    while (entries.size + extraEntries > options.maxEntries || totalBytes + extraBytes > options.maxBytes) {
      const candidate = [...entries.values()].find((entry) => entry.refs === 0);
      if (candidate === undefined) return;
      drop(candidate);
    }
  }

  return {
    retain(id, version, args) {
      let entry = entries.get(id);
      if (entry === undefined) {
        evictIdle(1, 0);
        entry = {
          id,
          version,
          args,
          refs: 0,
          failures: 0,
          stale: false,
          generation: 0,
          pending: false,
          snapshot: IDLE_SNAPSHOT,
          bytes: 0,
          retryTimer: null,
          idleTimer: null,
        };
        entries.set(id, entry);
        entry.refs += 1;
        enqueue(entry);
      } else {
        touch(entry);
        entry.refs += 1;
        if (entry.idleTimer !== null) {
          timers.clear(entry.idleTimer);
          entry.idleTimer = null;
        }
        entry.args = args;
        if (entry.version !== version || entry.stale) {
          entry.version = version;
          entry.failures = 0;
          enqueue(entry);
        } else if (entry.snapshot.status === "failed" && entry.retryTimer === null) {
          // A new caller asks again for what failed for good, or failed while nothing showed it.
          entry.failures = 0;
          enqueue(entry);
        }
      }
      const held = entry;
      let released = false;
      return () => {
        if (released) return;
        released = true;
        held.refs -= 1;
        if (held.refs > 0 || entries.get(held.id) !== held) return;
        held.idleTimer = timers.set(() => {
          held.idleTimer = null;
          if (held.refs === 0 && entries.get(held.id) === held) drop(held);
        }, options.idleMs);
        // The last view let go: if the cache is over budget, trim now instead of waiting
        // for the idle timeout or the next load.
        evictIdle();
      };
    },
    snapshot: (id) => entries.get(id)?.snapshot ?? IDLE_SNAPSHOT,
    subscribe(id, listener) {
      let set = listeners.get(id);
      if (set === undefined) {
        set = new Set();
        listeners.set(id, set);
      }
      set.add(listener);
      return () => {
        set.delete(listener);
        if (set.size === 0 && listeners.get(id) === set) listeners.delete(id);
      };
    },
    clear() {
      for (const entry of [...entries.values()]) drop(entry);
      totalBytes = 0;
    },
    invalidate(id) {
      const entry = entries.get(id);
      if (entry === undefined) return;
      entry.failures = 0;
      if (entry.refs > 0) enqueue(entry);
      else {
        entry.stale = true;
        entry.generation += 1;
      }
    },
    retryPending() {
      for (const entry of entries.values()) {
        if (entry.refs > 0 && (entry.snapshot.status === "failed" || entry.snapshot.status === "none")) {
          entry.failures = 0;
          enqueue(entry);
        }
      }
    },
    size: () => entries.size,
  };
}
