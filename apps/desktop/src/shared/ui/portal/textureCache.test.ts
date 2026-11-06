import { afterEach, describe, expect, it, vi } from "vitest";

import { bitmapBytes, createTextureCache, textureBudgetForPlatform, textureKey, texturePlatformForAgent, textures } from "./textureCache";
import { bakeWorld, currentWorldTarget, worldKey } from "./worldBakeQueue";

// World bakes run against fakes of the persistent cache, the worker and the
// artwork decoder, so only the cache and the bake coordination are real.
const renders = vi.hoisted(() => ({ count: 0 }));
vi.mock("./artCacheDb", () => ({ artCacheDb: { get: async () => null, put: async () => undefined } }));
vi.mock("./effectsClient", () => ({
  effects: {
    supported: async () => true,
    encode: async () => new Blob([]),
    bake: async () => ({ width: 1, height: 1, close: () => undefined }),
  },
}));
vi.mock("../art/catalogImages", () => ({
  catalogBitmap: async (_id: string, width: number, height: number) => {
    renders.count += 1;
    await new Promise((resolve) => setTimeout(resolve, 5));
    return { width, height, close: () => undefined };
  },
}));

interface FakeBitmap {
  width: number;
  height: number;
  closed: boolean;
  closeCount: number;
  close(): void;
}

function bitmap(width: number, height: number): ImageBitmap & FakeBitmap {
  const fake: FakeBitmap = {
    width,
    height,
    closed: false,
    closeCount: 0,
    close() {
      fake.closed = true;
      fake.closeCount += 1;
    },
  };
  return fake as ImageBitmap & FakeBitmap;
}

const key = (placeKey: string, look: "sky-light" | "night-dark" = "sky-light") =>
  textureKey({ look, kind: "world", placeKey, width: 10, height: 10, dpr: 1 });

describe("texture cache (design-system 5.3.4)", () => {
  it("keys by look, kind, place, size and device pixel ratio", () => {
    expect(textureKey({ look: "sky-dark", kind: "world", placeKey: "gen:a:0", width: 2160, height: 1350, dpr: 1.5 })).toBe(
      "sky-dark|world|gen:a:0|2160x1350@1.5",
    );
  });

  it("evicts the least recently used texture past the budget and closes it", () => {
    const cache = createTextureCache({ budgetBytes: bitmapBytes({ width: 10, height: 10 }) * 2 });
    const a = bitmap(10, 10);
    const b = bitmap(10, 10);
    const c = bitmap(10, 10);
    cache.put(key("a"), a);
    cache.put(key("b"), b);
    expect(cache.get(key("a"))).toBe(a);
    cache.put(key("c"), c);
    expect(cache.get(key("b"))).toBeNull();
    expect(b.closed).toBe(true);
    expect(cache.get(key("a"))).toBe(a);
    expect(cache.bytes()).toBe(800);
  });

  it("answers has() without marking the texture recently used", () => {
    const cache = createTextureCache({ budgetBytes: bitmapBytes({ width: 10, height: 10 }) * 2 });
    const a = bitmap(10, 10);
    const b = bitmap(10, 10);
    cache.put(key("a"), a);
    cache.put(key("b"), b);
    expect(cache.has(key("a"))).toBe(true);
    expect(cache.has(key("z"))).toBe(false);
    cache.put(key("c"), bitmap(10, 10));
    // "a" stayed least recently used, so it went first.
    expect(cache.has(key("a"))).toBe(false);
    expect(cache.has(key("b"))).toBe(true);
  });

  it("never evicts a pinned texture", () => {
    const cache = createTextureCache({ budgetBytes: 400 });
    const a = bitmap(10, 10);
    cache.put(key("a"), a);
    const unpin = cache.pin(key("a"));
    cache.put(key("b"), bitmap(10, 10));
    expect(cache.bytes()).toBe(800);
    expect(a.closed).toBe(false);
    unpin();
    expect(cache.get(key("a"))).toBeNull();
    expect(a.closed).toBe(true);
  });

  it("releases every other look's textures on an experience switch", () => {
    const cache = createTextureCache();
    const sky = bitmap(4, 4);
    const night = bitmap(4, 4);
    cache.put(key("a", "sky-light"), sky);
    cache.put(key("a", "night-dark"), night);
    cache.releaseExcept("night-dark");
    expect(cache.get(key("a", "sky-light"))).toBeNull();
    expect(sky.closed).toBe(true);
    expect(cache.get(key("a", "night-dark"))).toBe(night);
  });

  it("draws with drawImage and hands out clones, never its own bitmap", async () => {
    const clones: FakeBitmap[] = [];
    const cache = createTextureCache({
      clone: (source) => {
        const copy = bitmap(source.width, source.height);
        clones.push(copy);
        return Promise.resolve(copy);
      },
    });
    const a = bitmap(8, 6);
    cache.put(key("a"), a);
    const calls: unknown[][] = [];
    const ctx = {
      canvas: { width: 80, height: 60 },
      drawImage: (...args: unknown[]) => calls.push(args),
    } as unknown as CanvasRenderingContext2D;
    expect(cache.draw(key("a"), ctx)).toBe(true);
    expect(calls).toEqual([[a, 0, 0, 80, 60]]);
    const clone = await cache.cloneForRenderer(key("a"));
    expect(clone).not.toBe(a);
    expect(clones).toHaveLength(1);
    expect(cache.draw(key("missing"), ctx)).toBe(false);
  });

  it("replacing a texture closes the old bitmap and notifies subscribers", () => {
    const cache = createTextureCache();
    let notified = 0;
    cache.subscribe(() => {
      notified += 1;
    });
    const first = bitmap(2, 2);
    cache.put(key("a"), first);
    cache.put(key("a"), bitmap(2, 2));
    expect(first.closed).toBe(true);
    expect(cache.bytes()).toBe(16);
    cache.release(key("a"));
    expect(cache.bytes()).toBe(0);
    expect(notified).toBe(3);
  });

  it("keeps a replaced or released bitmap open while its key is pinned", () => {
    const cache = createTextureCache();
    const first = bitmap(2, 2);
    cache.put(key("a"), first);
    const unpin = cache.pin(key("a"));
    const second = bitmap(2, 2);
    cache.put(key("a"), second);
    cache.release(key("a"));
    expect(first.closed).toBe(false);
    expect(second.closed).toBe(false);
    unpin();
    expect(first.closed).toBe(true);
    expect(second.closed).toBe(true);
  });

  it("keeps the shown world and its glass copy through idle bakes of every Space", () => {
    const cache = createTextureCache();
    const world = bitmap(2160, 1350);
    const glass = bitmap(270, 169);
    cache.put(key("world-0"), world);
    cache.put(key("glass-0"), glass);
    const unpins = [cache.pin(key("world-0")), cache.pin(key("glass-0"))];
    for (let index = 1; index <= 8; index += 1) {
      cache.put(key(`world-${index}`), bitmap(2160, 1350));
      cache.put(key(`glass-${index}`), bitmap(2160, 1350));
    }
    expect(cache.get(key("world-0"))).toBe(world);
    expect(cache.get(key("glass-0"))).toBe(glass);
    for (const unpin of unpins) unpin();
  });
});

describe("texture ownership and world residency", () => {
  it("counts all pinned retired originals until the last idempotent unpin", () => {
    const cache = createTextureCache();
    const first = bitmap(2, 2);
    const second = bitmap(3, 2);
    const third = bitmap(4, 2);
    cache.put(key("a"), first);
    const unpin = cache.pin(key("a"));
    cache.put(key("a"), second);
    cache.put(key("a"), third);
    expect(cache.bytes()).toBe(16 + 24 + 32);
    cache.release(key("a"));
    expect(cache.bytes()).toBe(72);
    expect([first.closeCount, second.closeCount, third.closeCount]).toEqual([0, 0, 0]);
    unpin();
    unpin();
    expect(cache.bytes()).toBe(0);
    expect([first.closeCount, second.closeCount, third.closeCount]).toEqual([1, 1, 1]);
  });

  it("keeps retired bytes until both holders leave", () => {
    const cache = createTextureCache();
    const source = bitmap(2, 2);
    cache.put(key("a"), source);
    const first = cache.pin(key("a"));
    const second = cache.pin(key("a"));
    cache.release(key("a"));
    first();
    expect(cache.bytes()).toBe(16);
    expect(source.closeCount).toBe(0);
    second();
    expect(cache.bytes()).toBe(0);
    expect(source.closeCount).toBe(1);
  });

  it("holds an asynchronous clone source across replacement, release and budget pressure", async () => {
    let finish!: (value: ImageBitmap) => void;
    const source = bitmap(2, 2);
    const copy = bitmap(2, 2);
    const cache = createTextureCache({ budgetBytes: 16, clone: (input) => {
      expect(input).toBe(source);
      return new Promise((resolve) => { finish = resolve; });
    } });
    cache.put(key("a"), source);
    const cloning = cache.cloneForRenderer(key("a"));
    const replacement = bitmap(2, 2);
    cache.put(key("a"), replacement);
    cache.release(key("a"));
    const latest = bitmap(1, 1);
    cache.put(key("b"), latest);
    expect(cache.bytes()).toBe(36);
    expect(source.closeCount).toBe(0);
    expect(replacement.closeCount).toBe(0);
    finish(copy);
    expect(await cloning).toBe(copy);
    expect(cache.bytes()).toBe(4);
    expect([source.closeCount, replacement.closeCount, copy.closeCount, latest.closeCount]).toEqual([1, 1, 0, 0]);
  });

  it("releases a temporary clone pin on rejection after a deferred look release", async () => {
    let reject!: (error: Error) => void;
    const error = new Error("snapshot failed");
    const cache = createTextureCache({ clone: () => new Promise((_resolve, fail) => { reject = fail; }) });
    const source = bitmap(2, 2);
    cache.put(key("a"), source);
    const cloning = cache.cloneForRenderer(key("a"));
    const rejected = expect(cloning).rejects.toBe(error);
    cache.releaseExcept("night-dark");
    expect(cache.get(key("a"))).toBe(source);
    reject(error);
    await rejected;
    expect(cache.get(key("a"))).toBeNull();
    expect(cache.bytes()).toBe(0);
    expect(source.closeCount).toBe(1);
  });

  it("releases a clone pin when the clone implementation throws synchronously", async () => {
    const error = new Error("snapshot refused");
    const cache = createTextureCache({ clone: () => { throw error; } });
    const source = bitmap(2, 2);
    cache.put(key("a"), source);
    await expect(cache.cloneForRenderer(key("a"))).rejects.toBe(error);
    cache.release(key("a"));
    expect(source.closeCount).toBe(1);
    expect(cache.bytes()).toBe(0);
  });

  it("finishes a deferred obsolete-look release below budget and notifies at final unpin", () => {
    const cache = createTextureCache();
    const source = bitmap(2, 2);
    cache.put(key("a"), source);
    const unpin = cache.pin(key("a"));
    let changes = 0;
    cache.subscribe(() => { changes += 1; });
    cache.releaseExcept("night-dark");
    expect(cache.get(key("a"))).toBe(source);
    const drawImage = vi.fn();
    expect(cache.draw(key("a"), { canvas: { width: 2, height: 2 }, drawImage } as unknown as CanvasRenderingContext2D)).toBe(true);
    expect(drawImage).toHaveBeenCalledWith(source, 0, 0, 2, 2);
    expect(changes).toBe(0);
    unpin();
    expect(source.closeCount).toBe(1);
    expect(cache.has(key("a"))).toBe(false);
    expect(cache.bytes()).toBe(0);
    expect(changes).toBe(1);
  });

  it("cancels a pending look release when that look returns, without retaining displaced originals", () => {
    const cache = createTextureCache();
    const source = bitmap(2, 2);
    const replacement = bitmap(2, 2);
    cache.put(key("a"), source);
    const unpin = cache.pin(key("a"));
    cache.releaseExcept("night-dark");
    cache.put(key("a"), replacement);
    cache.releaseExcept("sky-light");
    unpin();
    expect(source.closeCount).toBe(1);
    expect(replacement.closeCount).toBe(0);
    expect(cache.get(key("a"))).toBe(replacement);
    expect(cache.bytes()).toBe(16);
  });

  it("evicts full explicit world groups by use, including glass with an opaque pipe key", () => {
    const cache = createTextureCache();
    const putWorld = (id: string) => {
      const world = bitmap(4, 4);
      const glass = bitmap(1, 1);
      const worldKey = key(`${id}|frame`);
      cache.put(worldKey, world, { worldGroup: worldKey });
      cache.put(`${worldKey}|glass-deep`, glass, { worldGroup: worldKey });
      return { worldKey, world, glass };
    };
    const a = putWorld("a");
    const b = putWorld("b");
    expect(cache.get(`${a.worldKey}|glass-deep`)).toBe(a.glass);
    const c = putWorld("c");
    expect([b.world.closeCount, b.glass.closeCount]).toEqual([1, 1]);
    expect(cache.has(b.worldKey)).toBe(false);
    expect(cache.has(`${b.worldKey}|glass-deep`)).toBe(false);
    expect([a.world.closeCount, a.glass.closeCount, c.world.closeCount, c.glass.closeCount]).toEqual([0, 0, 0, 0]);
    expect(cache.bytes()).toBe(136);
  });

  it("a missing-key producer pin and any glass member pin protect the entire world group", () => {
    const cache = createTextureCache({ budgetBytes: 36 });
    const firstKey = key("a");
    const secondKey = key("b");
    const unpinFirst = cache.pin(firstKey);
    const unpinGlass = cache.pin(`${secondKey}|glass`);
    const first = bitmap(2, 2);
    const second = bitmap(2, 2);
    const glass = bitmap(1, 1);
    cache.put(firstKey, first, { worldGroup: firstKey });
    cache.put(secondKey, second, { worldGroup: secondKey });
    cache.put(`${secondKey}|glass`, glass, { worldGroup: secondKey });
    const third = bitmap(2, 2);
    cache.put(key("c"), third, { worldGroup: key("c") });
    expect([first.closeCount, second.closeCount, glass.closeCount, third.closeCount]).toEqual([0, 0, 0, 0]);
    unpinFirst();
    expect(first.closeCount).toBe(1);
    expect(second.closeCount).toBe(0);
    expect(glass.closeCount).toBe(0);
    unpinGlass();
    expect(cache.bytes()).toBe(36);
  });

  it("keeps a newly inserted world and its glass together under a soft byte cap", () => {
    const cache = createTextureCache({ budgetBytes: 16 });
    const old = bitmap(2, 2);
    cache.put(key("a"), old, { worldGroup: key("a") });
    const current = bitmap(2, 2);
    const glass = bitmap(1, 1);
    cache.put(key("b"), current, { worldGroup: key("b") });
    cache.put(`${key("b")}|glass`, glass, { worldGroup: key("b") });
    expect(old.closeCount).toBe(1);
    expect([current.closeCount, glass.closeCount]).toEqual([0, 0]);
    expect(cache.bytes()).toBe(20);
    const unpin = cache.pin(key("b"));
    unpin();
    expect([current.closeCount, glass.closeCount]).toEqual([1, 1]);
    expect(cache.bytes()).toBe(0);
  });

  it("a pin on another group member keeps a released original counted until the group is free", () => {
    const cache = createTextureCache();
    const world = bitmap(2, 2);
    const glass = bitmap(1, 1);
    cache.put(key("a"), world, { worldGroup: key("a") });
    cache.put(`${key("a")}|glass`, glass, { worldGroup: key("a") });
    const unpin = cache.pin(`${key("a")}|glass`);
    cache.release(key("a"));
    expect(world.closeCount).toBe(0);
    expect(cache.bytes()).toBe(20);
    cache.releaseExcept("night-dark");
    expect(cache.get(`${key("a")}|glass`)).toBe(glass);
    unpin();
    expect([world.closeCount, glass.closeCount]).toEqual([1, 1]);
    expect(cache.bytes()).toBe(0);
  });

  it("same-bitmap puts neither double-count nor double-close and preserve explicit group metadata", () => {
    const cache = createTextureCache();
    const world = bitmap(2, 2);
    cache.put(key("a"), world, { worldGroup: key("a") });
    cache.put(key("a"), world);
    expect(cache.bytes()).toBe(16);
    cache.put(key("b"), bitmap(2, 2), { worldGroup: key("b") });
    cache.put(key("c"), bitmap(2, 2), { worldGroup: key("c") });
    expect(world.closeCount).toBe(1);
    expect(cache.has(key("a"))).toBe(false);
    expect(cache.bytes()).toBe(32);
  });

  it("missing-key clone is null and a producer intent pin still protects its later insertion", async () => {
    const cache = createTextureCache({ budgetBytes: 16 });
    const clone = vi.fn(async () => bitmap(2, 2));
    const absent = createTextureCache({ budgetBytes: 16, clone });
    expect(await absent.cloneForRenderer(key("missing"))).toBeNull();
    expect(clone).not.toHaveBeenCalled();
    const formerlyMissing = bitmap(2, 2);
    absent.put(key("missing"), formerlyMissing);
    absent.put(key("other"), bitmap(1, 1));
    expect(formerlyMissing.closeCount).toBe(1);
    expect(absent.bytes()).toBe(4);
    const unpin = cache.pin(key("a"));
    const source = bitmap(2, 2);
    cache.put(key("a"), source);
    cache.put(key("b"), bitmap(2, 2));
    expect(source.closeCount).toBe(0);
    unpin();
    expect(source.closeCount).toBe(1);
    expect(cache.bytes()).toBe(16);
  });

  it("selects explicit UA evidence, with desktop defaults for SSR and desktop touch devices", () => {
    expect(texturePlatformForAgent()).toBe("desktop");
    expect(texturePlatformForAgent({ userAgent: "Windows NT 10.0; Touch" })).toBe("desktop");
    expect(texturePlatformForAgent({ userAgent: "Macintosh; Intel Mac OS X" })).toBe("desktop");
    for (const userAgent of ["Android 15", "iPhone", "iPad", "iPod"]) {
      expect(texturePlatformForAgent({ userAgent })).toBe("mobile");
    }
    expect(texturePlatformForAgent({ userAgent: "Unknown", userAgentData: { mobile: true } })).toBe("mobile");
    expect(texturePlatformForAgent({ userAgent: "Unknown", userAgentData: { mobile: false } })).toBe("desktop");
    expect(textureBudgetForPlatform("desktop")).toBe(64 * 1024 * 1024);
    expect(textureBudgetForPlatform("mobile")).toBe(32 * 1024 * 1024);
    expect(textureBudgetForPlatform("desktop", 8)).toBe(64 * 1024 * 1024);
    expect(textureBudgetForPlatform("desktop", 4)).toBe(32 * 1024 * 1024);
    expect(textureBudgetForPlatform("mobile", 2)).toBe(8 * 1024 * 1024);
  });

  it("trims the least recently used unpinned textures down to a byte count", () => {
    const cache = createTextureCache({ budgetBytes: 1000 });
    const old = bitmap(5, 5), pinned = bitmap(5, 5), recent = bitmap(5, 5);
    cache.put(key("old"), old);
    cache.put(key("pinned"), pinned);
    cache.put(key("recent"), recent);
    const unpin = cache.pin(key("pinned"));
    const changed = vi.fn();
    cache.subscribe(changed);
    cache.trim(200);
    expect(old.closeCount).toBe(1);
    expect(pinned.closeCount).toBe(0);
    expect(recent.closeCount).toBe(0);
    expect(cache.bytes()).toBe(200);
    expect(changed).toHaveBeenCalledTimes(1);
    cache.trim(0);
    expect(recent.closeCount).toBe(1);
    expect(cache.has(key("pinned"))).toBe(true);
    unpin();
  });

  it("applies the injected mobile32 and desktop64 budgets at the owned pixel boundary", () => {
    for (const platform of ["mobile", "desktop"] as const) {
      const cache = createTextureCache({ platform });
      const full = bitmap(4096, platform === "mobile" ? 2048 : 4096);
      cache.put(key("full"), full);
      expect(cache.bytes()).toBe(textureBudgetForPlatform(platform));
      const extra = bitmap(1, 1);
      cache.put(key("extra"), extra);
      expect(full.closeCount).toBe(1);
      expect(extra.closeCount).toBe(0);
      expect(cache.bytes()).toBe(4);
    }
  });
});

describe("world bakes (design-system 5.3.4)", () => {
  const globals = globalThis as unknown as Record<string, unknown>;
  afterEach(() => {
    for (const name of ["window", "createImageBitmap"]) Reflect.deleteProperty(globals, name);
  });

  it("shares one bake between concurrent callers of one world", async () => {
    globals.window = { innerWidth: 40, innerHeight: 30 };
    globals.createImageBitmap = async (source: ImageBitmap) => ({ width: source.width, height: source.height, close: () => undefined });
    const place = { kind: "catalog", id: "sky-copenhagen" } as const;
    const target = currentWorldTarget();
    const [first, second] = await Promise.all([bakeWorld(place, target), bakeWorld(place, target)]);
    expect(first).toBe(worldKey(place, target));
    expect(second).toBe(first);
    expect(renders.count).toBe(1);
    expect(textures.get(worldKey(place, target, "world-glass"))).not.toBeNull();
  });
});
