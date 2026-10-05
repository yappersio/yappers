import { artworkSources } from "./artworkDecoder";

export interface HeaderImageSpec {
  source: string;
  sourceWidth: number;
  sourceHeight: number;
  boxWidth: number;
  boxHeight: number;
  dpr: number;
  framing: { positionX: number; positionY: number; displayHeight: number };
}

/** CSS percentage positions align the same percentage point of box and image. */
export function headerImagePlacement(spec: HeaderImageSpec) {
  const values = [spec.sourceWidth, spec.sourceHeight, spec.boxWidth, spec.boxHeight, spec.dpr,
    spec.framing.displayHeight];
  if (values.some((value) => !Number.isFinite(value) || value <= 0) ||
      !Number.isFinite(spec.framing.positionX) || !Number.isFinite(spec.framing.positionY)) {
    throw new RangeError("Invalid header image geometry");
  }
  const height = spec.framing.displayHeight;
  const width = height * spec.sourceWidth / spec.sourceHeight;
  return {
    left: (spec.boxWidth - width) * spec.framing.positionX,
    top: (spec.boxHeight - height) * spec.framing.positionY,
    width, height,
    outputWidth: Math.max(1, Math.round(spec.boxWidth * spec.dpr)),
    outputHeight: Math.max(1, Math.round(spec.boxHeight * spec.dpr)),
  };
}

/** Draws the exact CSS framing, with transparent pixels outside the source. */
async function makeHeaderImage(spec: HeaderImageSpec): Promise<Blob> {
  const placement = headerImagePlacement(spec);
  return artworkSources.withArtwork(spec.source, async (master) => {
    const canvas = document.createElement("canvas");
    canvas.width = placement.outputWidth;
    canvas.height = placement.outputHeight;
    try {
      const ctx = canvas.getContext("2d");
      if (ctx === null) throw new Error("No header 2D canvas");
      ctx.drawImage(master, placement.left * spec.dpr, placement.top * spec.dpr,
        placement.width * spec.dpr, placement.height * spec.dpr);
      return await new Promise<Blob>((resolve, reject) => {
        canvas.toBlob((blob) => blob === null ? reject(new Error("Header encode failed")) : resolve(blob), "image/png");
      });
    } finally {
      canvas.width = 0;
      canvas.height = 0;
    }
  });
}

export interface HeaderImageLease {
  /** A fulfilled URL may be retired after release: check activity before adoption. */
  readonly ready: Promise<string>;
  isActive(): boolean;
  release(): void;
}
interface Entry {
  key: string;
  ready: Promise<string>;
  url: string | null;
  bytes: number;
  users: number;
  retired: boolean;
}

/** Encoded-byte soft bounds; active CSS consumers own their URL until release. */
export function createHeaderImageCache(options: {
  maxEntries: number;
  budgetBytes: number;
  make?: (spec: HeaderImageSpec) => Promise<Blob>;
  createUrl?: (blob: Blob) => string;
  revokeUrl?: (url: string) => void;
}) {
  if (!Number.isSafeInteger(options.maxEntries) || options.maxEntries < 0 ||
      !Number.isSafeInteger(options.budgetBytes) || options.budgetBytes < 0) throw new RangeError("Invalid header cache bounds");
  const make = options.make ?? makeHeaderImage;
  const createUrl = options.createUrl ?? ((blob: Blob) => URL.createObjectURL(blob));
  const revokeUrl = options.revokeUrl ?? ((url: string) => URL.revokeObjectURL(url));
  const entries = new Map<string, Entry>();
  const owned = new Set<Entry>();
  const bytes = () => [...owned].reduce((sum, entry) => sum + entry.bytes, 0);
  function forget(entry: Entry) {
    if (entries.get(entry.key) === entry) entries.delete(entry.key);
  }
  function revoke(entry: Entry) {
    if (!entry.retired || entry.users !== 0 || entry.url === null) return;
    const url = entry.url;
    entry.url = null; entry.bytes = 0; owned.delete(entry);
    revokeUrl(url);
  }
  function retire(entry: Entry) {
    forget(entry); entry.retired = true; revoke(entry);
  }
  function trim() {
    while (entries.size > options.maxEntries || bytes() > options.budgetBytes) {
      const candidate = [...entries.values()].find((entry) => entry.users === 0 && entry.url !== null);
      if (candidate === undefined) break;
      retire(candidate);
    }
  }
  return {
    bytes,
    size: () => entries.size,
    clear() { for (const entry of [...entries.values()]) retire(entry); },
    acquire(spec: HeaderImageSpec): HeaderImageLease {
      spec = { ...spec, framing: { ...spec.framing } };
      headerImagePlacement(spec);
      const key = JSON.stringify([spec.source, spec.sourceWidth, spec.sourceHeight, spec.boxWidth, spec.boxHeight,
        spec.dpr, spec.framing.positionX, spec.framing.positionY, spec.framing.displayHeight]);
      let entry = entries.get(key);
      if (entry === undefined) {
        const made = Promise.resolve().then(() => make(spec));
        const fresh: Entry = { key, ready: Promise.resolve(""), url: null, bytes: 0, users: 0, retired: false };
        fresh.ready = made.then((blob) => {
          const url = createUrl(blob);
          fresh.url = url; fresh.bytes = blob.size;
          revoke(fresh); trim();
          return url;
        }).catch((error: unknown) => {
          forget(fresh); fresh.retired = true; owned.delete(fresh); throw error;
        });
        void fresh.ready.catch(() => undefined);
        entries.set(key, fresh); owned.add(fresh); entry = fresh;
      }
      const held = entry;
      entries.delete(key); entries.set(key, held);
      held.users += 1;
      let active = true;
      return {
        ready: held.ready,
        isActive: () => active,
        release() {
          if (!active) return;
          active = false; held.users -= 1;
          if (held.users === 0 && held.url === null) retire(held);
          revoke(held); trim();
        },
      };
    },
  };
}

export const headerImages = createHeaderImageCache({ maxEntries: 16, budgetBytes: 4 * 1024 * 1024 });

export type HeaderImageSource = Omit<HeaderImageSpec, "boxWidth" | "boxHeight"> & {fit?:"cover"};

/** Keeps the adopted CSS URL owned until a replacement is synchronously installed. */
export function observeHeaderImage(
  element: HTMLElement,
  initial: HeaderImageSource,
  adopt: (url: string) => void,
  options: {
    cache?: Pick<ReturnType<typeof createHeaderImageCache>, "acquire">;
    observe?: (element: HTMLElement, resized: (width: number, height: number) => void) => () => void;
  } = {},
) {
  const cache = options.cache ?? headerImages;
  let source = initial;
  let sourceKey = JSON.stringify(source);
  let box: { width: number; height: number } | null = null;
  let pending: HeaderImageLease | null = null;
  let adopted: HeaderImageLease | null = null;
  let generation = 0;
  let disposed = false;
  function request() {
    if (disposed || box === null) return;
    const mine = ++generation;
    pending?.release();
    const framing=source.fit==="cover"?{positionX:.5,positionY:.5,displayHeight:Math.max(box.height,box.width*source.sourceHeight/source.sourceWidth)}:source.framing;
    const lease = cache.acquire({ ...source,framing, boxWidth: box.width, boxHeight: box.height });
    pending = lease;
    void lease.ready.then((url) => {
      if (disposed || mine !== generation || !lease.isActive()) return;
      try {
        // The consumer installs the URL synchronously before the old owner can
        // be released/revoked. A queued React state update is not this contract.
        adopt(url);
      } catch {
        pending = null; lease.release(); return;
      }
      const previous = adopted;
      adopted = lease; pending = null;
      previous?.release();
    }, () => {
      if (pending === lease) pending = null;
      lease.release();
    });
  }
  const resized = (width: number, height: number) => {
    if (disposed || !Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) return;
    if (box?.width === width && box.height === height) return;
    box = { width, height }; request();
  };
  const observe = options.observe ?? ((node: HTMLElement, resize: typeof resized) => {
    const observer = new ResizeObserver(([entry]) => {
      if (entry !== undefined) resize(entry.contentRect.width, entry.contentRect.height);
    });
    observer.observe(node);
    return () => observer.disconnect();
  });
  const stop = observe(element, resized);
  return {
    update(next: HeaderImageSource) {
      const key = JSON.stringify(next);
      if (disposed || key === sourceKey) return;
      source = next; sourceKey = key; request();
    },
    dispose() {
      if (disposed) return;
      disposed = true; generation += 1; stop();
      pending?.release(); adopted?.release();
      pending = null; adopted = null;
    },
  };
}
