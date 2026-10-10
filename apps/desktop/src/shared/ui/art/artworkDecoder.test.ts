import { afterEach, describe, expect, it, vi } from "vitest";

import { createArtworkDecoder, decodeArtworkSource, InactiveArtworkSourceLeaseError } from "./artworkDecoder";

function bitmap() {
  return { width: 2944, height: 1648, close: vi.fn() } as ImageBitmap & { close: ReturnType<typeof vi.fn> };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

afterEach(() => vi.unstubAllGlobals());

describe("bounded idle source ownership", () => {
  function image(width = 10, height = 10) {
    const source = { naturalWidth: width, naturalHeight: height } as HTMLImageElement;
    return { source, release: vi.fn() };
  }

  it("reuses a warm HTML source and evicts the least recently borrowed idle URL", async () => {
    const values = { a: image(), b: image(), c: image() };
    const load = vi.fn(async (key: keyof typeof values) => values[key]);
    const decoder = createArtworkDecoder(load, { maxEntries: 2, budgetBytes: 800 });
    for (const key of ["a", "b", "a", "c"] as const) await decoder.withArtwork(key, source => expect(source).toBe(values[key].source));
    expect(load.mock.calls.map(call => call[0])).toEqual(["a", "b", "c"]);
    expect(values.b.release).toHaveBeenCalledTimes(1);
    expect(values.a.release).not.toHaveBeenCalled();
    expect(values.c.release).not.toHaveBeenCalled();
    expect(decoder.size()).toBe(2); expect(decoder.bytes()).toBe(800);
    decoder.clear(); decoder.clear();
    expect(values.a.release).toHaveBeenCalledTimes(1); expect(values.c.release).toHaveBeenCalledTimes(1);
    expect(decoder.bytes()).toBe(0);
  });

  it("uses natural pixel dimensions for the soft byte bound and releases an oversized idle source", async () => {
    const owner = image(20, 20);
    const decoder = createArtworkDecoder(async (_key: string) => owner, { maxEntries: 2, budgetBytes: 400 });
    const lease = decoder.acquire("large"); await lease.ready;
    expect(decoder.bytes()).toBe(1600); expect(owner.release).not.toHaveBeenCalled();
    lease.release(); lease.release();
    expect(owner.release).toHaveBeenCalledTimes(1); expect(decoder.bytes()).toBe(0); expect(decoder.size()).toBe(0);
  });

  it("protects a retired source through the last async borrow and counts it beside a newer same-URL owner", async () => {
    const old = image(), fresh = image(), started = deferred<void>(), pending = deferred<void>();
    const load = vi.fn<(key: string) => Promise<typeof old>>().mockResolvedValueOnce(old).mockResolvedValueOnce(fresh);
    const decoder = createArtworkDecoder(load, { maxEntries: 1, budgetBytes: 400 });
    const lease = decoder.acquire("same");
    const work = lease.borrow(async source => { expect(source).toBe(old.source); started.resolve(); await pending.promise; });
    await started.promise; lease.release(); decoder.clear();
    const newer = decoder.acquire("same"); expect(await newer.ready).toBe(fresh.source);
    expect(decoder.bytes()).toBe(800); expect(old.release).not.toHaveBeenCalled();
    pending.resolve(); await work;
    expect(old.release).toHaveBeenCalledTimes(1); expect(fresh.release).not.toHaveBeenCalled();
    expect(decoder.bytes()).toBe(400); newer.release();
    await decoder.withArtwork("same", source => expect(source).toBe(fresh.source));
    expect(load).toHaveBeenCalledTimes(2); decoder.clear(); expect(fresh.release).toHaveBeenCalledTimes(1);
  });

  it("cleans an abandoned pending result instead of caching it over a newer same-URL generation", async () => {
    const old = image(), fresh = image(), pending = deferred<typeof old>();
    const load = vi.fn<(key: string) => Promise<typeof old>>().mockImplementationOnce(() => pending.promise).mockResolvedValueOnce(fresh);
    const decoder = createArtworkDecoder(load, { maxEntries: 2, budgetBytes: 800 });
    const cancelled = decoder.acquire("same"); cancelled.release();
    const current = decoder.acquire("same"); await current.ready;
    pending.resolve(old); await cancelled.ready;
    expect(old.release).toHaveBeenCalledTimes(1); expect(fresh.release).not.toHaveBeenCalled();
    current.release(); expect(decoder.bytes()).toBe(400);
    await decoder.withArtwork("same", source => expect(source).toBe(fresh.source));
    expect(load).toHaveBeenCalledTimes(2); decoder.clear();
  });

  it("evicts idle sources while active leases exceed the bound without invalidating a callback", async () => {
    const a = image(), b = image(), c = image();
    const values = { a, b, c };
    const decoder = createArtworkDecoder(async (key: keyof typeof values) => values[key], { maxEntries: 1, budgetBytes: 400 });
    const first = decoder.acquire("a"), second = decoder.acquire("b");
    await first.ready; await second.ready;
    await decoder.withArtwork("c", () => undefined);
    expect(c.release).toHaveBeenCalledTimes(1); expect(a.release).not.toHaveBeenCalled(); expect(b.release).not.toHaveBeenCalled();
    expect(decoder.bytes()).toBe(800);
    first.release(); expect(a.release).toHaveBeenCalledTimes(1);
    await expect(second.borrow(source => source.naturalWidth)).resolves.toBe(10);
    second.release(); expect(b.release).not.toHaveBeenCalled(); decoder.clear();
  });

  it("rejects invalid idle bounds before starting a source loader", () => {
    const load = vi.fn(async (_key: string) => image());
    expect(() => createArtworkDecoder(load, { maxEntries: -1, budgetBytes: 1 })).toThrow(RangeError);
    expect(() => createArtworkDecoder(load, { maxEntries: 1, budgetBytes: Number.NaN })).toThrow(RangeError);
    expect(load).not.toHaveBeenCalled();
  });
});

describe("shared source decoder", () => {
  it("shares source work across consumers but releases each full master at last use", async () => {
    const master = bitmap();
    const load = vi.fn(async () => master);
    const decoder = createArtworkDecoder(load);
    const a = decoder.acquire("catalog/night/istanbul.avif");
    const b = decoder.acquire("catalog/night/istanbul.avif");
    await a.ready; await b.ready;
    expect(load).toHaveBeenCalledTimes(1);
    a.release();
    expect(master.close).not.toHaveBeenCalled();
    b.release(); b.release();
    expect(master.close).toHaveBeenCalledTimes(1);
    const fresh = bitmap();
    load.mockResolvedValueOnce(fresh);
    const again = decoder.acquire("catalog/night/istanbul.avif");
    expect(await again.ready).toBe(fresh);
    expect(load).toHaveBeenCalledTimes(2);
    again.release();
  });

  it("closes late cancellation and gives different URL keys distinct owners", async () => {
    const pending = deferred<ImageBitmap>();
    const other = bitmap();
    const decoder = createArtworkDecoder((key: string) => key === "pending" ? pending.promise : Promise.resolve(other));
    const abandoned = decoder.acquire("pending");
    const active = decoder.acquire("other");
    abandoned.release();
    await active.ready;
    const late = bitmap();
    pending.resolve(late);
    await abandoned.ready;
    expect(late.close).toHaveBeenCalledTimes(1);
    expect(other.close).not.toHaveBeenCalled();
    active.release();
  });

  it("keeps a master through callback awaits and closes it on callback failure", async () => {
    const master = bitmap();
    const pending = deferred<void>();
    const started = deferred<void>();
    const decoder = createArtworkDecoder(async (_key: string) => master);
    const failure = new Error("encode failed");
    const work = decoder.withArtwork("source", async (source) => {
      started.resolve();
      await pending.promise;
      expect(source.close).not.toHaveBeenCalled();
      throw failure;
    });
    await started.promise;
    expect(master.close).not.toHaveBeenCalled();
    pending.resolve();
    await expect(work).rejects.toBe(failure);
    expect(master.close).toHaveBeenCalledTimes(1);
  });

  it("passes the original decode failure to all users and allows retry", async () => {
    const failure = new Error("invalid image");
    const load = vi.fn<(url: string) => Promise<ImageBitmap>>().mockRejectedValueOnce(failure).mockResolvedValue(bitmap());
    const decoder = createArtworkDecoder(load);
    const a = decoder.acquire("url"); const b = decoder.acquire("url");
    await expect(a.ready).rejects.toBe(failure);
    await expect(b.ready).rejects.toBe(failure);
    a.release(); b.release();
    await decoder.withArtwork("url", (source) => expect(source.width).toBe(2944));
    expect(load).toHaveBeenCalledTimes(2);
  });
});

describe("owned native HTML source leases", () => {
  function installImages(decode: (index: number) => Promise<void> = async () => undefined) {
    const images: FakeImage[] = [];
    class FakeImage {
      private source = "";
      get src() { return this.source; }
      set src(value: string) { this.source = value; if (value === "") this.clear(value); }
      decoding = "";
      readonly naturalWidth = 2944;
      readonly naturalHeight = 1648;
      readonly clear = vi.fn();
      readonly index: number;
      constructor() { this.index = images.length; images.push(this); }
      decode() { return decode(this.index); }
    }
    vi.stubGlobal("Image", FakeImage);
    return images;
  }

  it("waits for native decode without allocating a full snapshot and leaves direct cleanup to its owner", async () => {
    const decoded = deferred<void>();
    const images = installImages(() => decoded.promise);
    const snapshot = vi.fn(); vi.stubGlobal("createImageBitmap", snapshot);
    const work = decodeArtworkSource("catalog.avif");
    expect(images[0].src).toBe("catalog.avif");
    expect(images[0].decoding).toBe("async");
    expect(images[0].clear).not.toHaveBeenCalled();
    decoded.resolve();
    const owner = await work;
    expect(owner.source).toBe(images[0]);
    expect(owner.source.naturalWidth).toBe(2944);
    expect(owner.source.naturalHeight).toBe(1648);
    expect(snapshot).not.toHaveBeenCalled();
    expect(images[0].src).toBe("catalog.avif");
    owner.release(); owner.release();
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
    expect(images[0].src).toBe("");
  });

  it("clears only the failed native source immediately and preserves the decode exception", async () => {
    const failure = new Error("native decode failure");
    const images = installImages(async () => { throw failure; });
    const snapshot = vi.fn(); vi.stubGlobal("createImageBitmap", snapshot);
    await expect(decodeArtworkSource("invalid.avif")).rejects.toBe(failure);
    expect(snapshot).not.toHaveBeenCalled();
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
    expect(images[0].src).toBe("");
  });

  it("holds its HTML source through a sized snapshot and encode await without closing the caller-owned output", async () => {
    const images = installImages();
    const snapshot = deferred<ImageBitmap>(), encode = deferred<void>();
    const snapshotStarted = deferred<void>(), encodeStarted = deferred<void>();
    const resized = { ...bitmap(), width: 96, height: 96 };
    const make = vi.fn((image: HTMLImageElement) => {
      expect(image).toBe(images[0]);
      expect(image.src).toBe("catalog.avif");
      snapshotStarted.resolve(); return snapshot.promise;
    });
    vi.stubGlobal("createImageBitmap", make);
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const lease = decoder.acquire("catalog.avif");
    const work = lease.borrow(async (image) => {
      const owned = await createImageBitmap(image, 0, 0, 256, 256, { resizeWidth: 96, resizeHeight: 96 });
      encodeStarted.resolve(); await encode.promise;
      expect(images[0].src).toBe("catalog.avif");
      return owned;
    });
    await snapshotStarted.promise; lease.release();
    expect(images[0].clear).not.toHaveBeenCalled();
    snapshot.resolve(resized); await encodeStarted.promise;
    expect(images[0].clear).not.toHaveBeenCalled();
    encode.resolve(); await expect(work).resolves.toBe(resized);
    expect(make).toHaveBeenCalledTimes(1);
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
    expect(resized.close).not.toHaveBeenCalled();
    resized.close();
  });

  it("preserves a failed consumer snapshot and cleans the source only after that await rejects", async () => {
    const images = installImages(), pending = deferred<ImageBitmap>(), started = deferred<void>();
    const failure = new Error("sized snapshot failure");
    vi.stubGlobal("createImageBitmap", vi.fn(() => { started.resolve(); return pending.promise; }));
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const work = decoder.withArtwork("catalog.avif", (image) => createImageBitmap(image));
    const rejected = expect(work).rejects.toBe(failure);
    await started.promise; expect(images[0].clear).not.toHaveBeenCalled();
    pending.reject(failure); await rejected;
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
  });

  it("shares one native source and protects an already-started borrow after both sibling leases release", async () => {
    const images = installImages(), pending = deferred<void>(), started = deferred<void>();
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const a = decoder.acquire("catalog.avif"), b = decoder.acquire("catalog.avif");
    const work = a.borrow(async (image) => {
      expect(image).toBe(images[0]); started.resolve(); await pending.promise;
      expect(image.src).toBe("catalog.avif");
    });
    await started.promise;
    expect(await b.ready).toBe(images[0]); expect(images).toHaveLength(1);
    a.release(); b.release(); b.release();
    expect(images[0].clear).not.toHaveBeenCalled();
    pending.resolve(); await work;
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
  });

  it("cleans a cancelled late decode without removing a newer same-URL generation", async () => {
    const oldDecode = deferred<void>();
    const images = installImages((index) => index === 0 ? oldDecode.promise : Promise.resolve());
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const old = decoder.acquire("same.avif");
    await Promise.resolve(); old.release();
    const fresh = decoder.acquire("same.avif");
    expect(await fresh.ready).toBe(images[1]);
    oldDecode.resolve(); expect(await old.ready).toBe(images[0]);
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
    expect(images[1].src).toBe("same.avif"); expect(images[1].clear).not.toHaveBeenCalled();
    const sibling = decoder.acquire("same.avif");
    expect(await sibling.ready).toBe(images[1]); expect(images).toHaveLength(2);
    fresh.release(); expect(images[1].clear).not.toHaveBeenCalled();
    sibling.release(); expect(images[1].clear).toHaveBeenCalledExactlyOnceWith("");
  });

  it("keeps a newer same-URL entry when a cancelled old native decode rejects", async () => {
    const oldDecode = deferred<void>(), failure = new Error("old source failed");
    const images = installImages((index) => index === 0 ? oldDecode.promise : Promise.resolve());
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const old = decoder.acquire("same.avif");
    await Promise.resolve(); old.release();
    const fresh = decoder.acquire("same.avif"); await fresh.ready;
    oldDecode.reject(failure); await expect(old.ready).rejects.toBe(failure);
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
    const sibling = decoder.acquire("same.avif");
    expect(await sibling.ready).toBe(images[1]); expect(images).toHaveLength(2);
    fresh.release(); sibling.release();
    expect(images[1].clear).toHaveBeenCalledExactlyOnceWith("");
  });

  it("requires activity checking after fulfilled readiness and refuses a cancelled callback", async () => {
    const images = installImages();
    const decoder = createArtworkDecoder(decodeArtworkSource);
    const lease = decoder.acquire("catalog.avif"); await lease.ready;
    const continuation = lease.ready.then((image) => {
      expect(image).toBe(images[0]); expect(lease.isActive()).toBe(false);
      expect(images[0].src).toBe("");
    });
    lease.release(); await continuation;
    await expect(lease.ready).resolves.toBe(images[0]);
    const use = vi.fn();
    await expect(lease.borrow(use)).rejects.toBeInstanceOf(InactiveArtworkSourceLeaseError);
    expect(use).not.toHaveBeenCalled();
    expect(images[0].clear).toHaveBeenCalledExactlyOnceWith("");
  });

  it("preserves an explicit owner's receiver and original synchronous consumer exception", async () => {
    const master = bitmap(), failure = new Error("consumer failed");
    const owner = { source: master, released: false, release: vi.fn(function (this: { released: boolean }) {
      this.released = true; master.close();
    }) };
    const decoder = createArtworkDecoder(async (_url: string) => owner);
    await expect(decoder.withArtwork("one", () => { throw failure; })).rejects.toBe(failure);
    expect(owner.released).toBe(true); expect(owner.release).toHaveBeenCalledTimes(1);
    expect(master.close).toHaveBeenCalledTimes(1);
  });
});
