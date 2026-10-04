import { describe, expect, it, vi } from "vitest";

import { createArtworkBitmapCache, InactiveBitmapLeaseError } from "./artworkBitmapCache";

function bitmap(width = 10, height = 10) {
  return { width, height, close: vi.fn() } as ImageBitmap & { close: ReturnType<typeof vi.fn> };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

const bounded = () => createArtworkBitmapCache({ maxEntries: 2, budgetBytes: 800 });

describe("leased sized bitmap cache", () => {
  it("deduplicates pending work and closes LRU ready outputs at the entry bound", async () => {
    const cache = createArtworkBitmapCache({ maxEntries: 2, budgetBytes: 10_000 });
    const a = bitmap();
    const make = vi.fn(async () => a);
    const first = cache.acquire("a", make);
    const second = cache.acquire("a", make);
    expect(await first.ready).toBe(a);
    expect(await second.ready).toBe(a);
    expect(make).toHaveBeenCalledTimes(1);
    first.release(); second.release();
    const b = bitmap();
    const next = cache.acquire("b", async () => b);
    await next.ready; next.release();
    const touch = cache.acquire("a", async () => { throw new Error("cached"); });
    await touch.ready; touch.release();
    const c = cache.acquire("c", async () => bitmap());
    await c.ready; c.release();
    expect(b.close).toHaveBeenCalledTimes(1);
    expect(a.close).not.toHaveBeenCalled();
    cache.clear();
    expect(a.close).toHaveBeenCalledTimes(1);
  });

  it("enforces the byte budget independently of entry count", async () => {
    const cache = createArtworkBitmapCache({ maxEntries: 48, budgetBytes: 400 });
    const a = bitmap();
    const first = cache.acquire("a", async () => a);
    await first.ready; first.release();
    const second = cache.acquire("b", async () => bitmap());
    await second.ready;
    expect(a.close).toHaveBeenCalledTimes(1);
    expect(cache.bytes()).toBe(400);
    second.release(); cache.clear();
    expect(cache.bytes()).toBe(0);
  });

  it("keeps active and retired owners counted and never forces them closed", async () => {
    const cache = bounded();
    const old = bitmap(20, 20);
    const lease = cache.acquire("same", async () => old);
    await lease.ready;
    expect(cache.bytes()).toBe(1600);
    cache.clear();
    const fresh = bitmap();
    const replacement = cache.acquire("same", async () => fresh);
    await replacement.ready;
    expect(cache.bytes()).toBe(2000);
    expect(old.close).not.toHaveBeenCalled();
    lease.release();
    expect(old.close).toHaveBeenCalledTimes(1);
    expect(cache.bytes()).toBe(400);
    expect(replacement.isActive()).toBe(true);
    replacement.release(); cache.clear();
  });

  it("closes abandoned pending results without removing a newer same-key generation", async () => {
    const cache = bounded();
    const pending = deferred<ImageBitmap>();
    const abandoned = cache.acquire("same", () => pending.promise);
    abandoned.release(); abandoned.release();
    const fresh = bitmap();
    const makeFresh = vi.fn(async () => fresh);
    const replacement = cache.acquire("same", makeFresh);
    await replacement.ready;
    const old = bitmap();
    pending.resolve(old);
    await abandoned.ready;
    expect(old.close).toHaveBeenCalledTimes(1);
    const third = cache.acquire("same", makeFresh);
    expect(await third.ready).toBe(fresh);
    expect(makeFresh).toHaveBeenCalledTimes(1);
    expect(fresh.close).not.toHaveBeenCalled();
    third.release(); replacement.release(); cache.clear();
  });

  it("preserves a new entry after an abandoned old decode rejects", async () => {
    const cache = bounded();
    const pending = deferred<ImageBitmap>();
    const old = cache.acquire("same", () => pending.promise);
    old.release();
    const fresh = bitmap();
    const newer = cache.acquire("same", async () => fresh);
    await newer.ready;
    const reason = new Error("old decode failed");
    pending.reject(reason);
    await expect(old.ready).rejects.toBe(reason);
    const again = cache.acquire("same", async () => { throw new Error("not reused"); });
    expect(await again.ready).toBe(fresh);
    again.release(); newer.release(); cache.clear();
  });

  it("does not pretend fulfilled readiness can reject after release", async () => {
    const cache = createArtworkBitmapCache({ maxEntries: 0, budgetBytes: 0 });
    const value = bitmap();
    const lease = cache.acquire("one", async () => value);
    await lease.ready;
    const continuation = lease.ready.then((ready) => {
      expect(ready).toBe(value);
      expect(lease.isActive()).toBe(false);
      if (lease.isActive()) throw new Error("inactive result must not be adopted");
    });
    lease.release();
    await continuation;
    await expect(lease.ready).resolves.toBe(value);
    const use = vi.fn();
    await expect(lease.borrow(use)).rejects.toBeInstanceOf(InactiveBitmapLeaseError);
    expect(use).not.toHaveBeenCalled();
    expect(value.close).toHaveBeenCalledTimes(1);
  });

  it("protects a started async borrower after external cleanup and cache clear", async () => {
    const cache = bounded();
    const value = bitmap();
    const idle = deferred<void>();
    const started = deferred<void>();
    const lease = cache.acquire("idle picture", async () => value);
    const work = lease.borrow(async (picture) => {
      started.resolve();
      await idle.promise;
      expect(picture).toBe(value);
      expect(value.close).not.toHaveBeenCalled();
      return "painted";
    });
    await started.promise;
    lease.release(); cache.clear();
    expect(cache.bytes()).toBe(400);
    expect(value.close).not.toHaveBeenCalled();
    idle.resolve();
    await expect(work).resolves.toBe("painted");
    expect(value.close).toHaveBeenCalledTimes(1);
    expect(cache.bytes()).toBe(0);
  });

  it("releases only the rejected callback hold; a sibling remains usable", async () => {
    const cache = bounded();
    const value = bitmap();
    const a = cache.acquire("shared", async () => value);
    const b = cache.acquire("shared", async () => value);
    const failure = new Error("snapshot failed");
    await expect(a.borrow(() => { throw failure; })).rejects.toBe(failure);
    a.release(); a.release(); cache.clear();
    await expect(b.borrow((picture) => picture.width)).resolves.toBe(10);
    expect(value.close).not.toHaveBeenCalled();
    b.release();
    expect(value.close).toHaveBeenCalledTimes(1);
  });

  it("retries after the original maker failure and closes caller-owned outputs only via their owner", async () => {
    const cache = bounded();
    const failure = new Error("decode failed");
    const failed = cache.acquire("retry", () => { throw failure; });
    await expect(failed.ready).rejects.toBe(failure);
    failed.release();
    const cached = bitmap();
    const ownedResize = bitmap(3, 4);
    const successful = cache.acquire("retry", async () => cached);
    await expect(successful.borrow(() => ownedResize)).resolves.toBe(ownedResize);
    successful.release(); cache.clear();
    expect(cached.close).toHaveBeenCalledTimes(1);
    expect(ownedResize.close).not.toHaveBeenCalled();
    ownedResize.close();
  });

  it("refuses invalid bounds before starting work", () => {
    expect(() => createArtworkBitmapCache({ maxEntries: -1, budgetBytes: 1 })).toThrow(RangeError);
    expect(() => createArtworkBitmapCache({ maxEntries: 1, budgetBytes: Number.NaN })).toThrow(RangeError);
  });

});
