import { afterEach, describe, expect, it, vi } from "vitest";

import { bitmapBytes, createTextureCache, textureKey, textures } from "./textureCache";
import { bakeWorld, currentWorldTarget, worldKey } from "./worldBakeQueue";

// World bakes run against fakes of the persistent cache, the worker and the
// artwork decoder, so only the cache and the bake coordination are real.
const renders = vi.hoisted(() => ({ count: 0 }));
vi.mock("./artCacheDb", () => ({ artCacheDb: { get: async () => null, put: async () => undefined } }));
vi.mock("./effectsClient", () => ({
  effects: {
    encode: async () => new Blob([]),
    bake: async () => ({ width: 1, height: 1, close: () => undefined }),
  },
}));
vi.mock("../art/artworks", () => ({
  artworkBitmap: async (_id: string, width: number, height: number) => {
    renders.count += 1;
    await new Promise((resolve) => setTimeout(resolve, 5));
    return { width, height, close: () => undefined };
  },
}));

interface FakeBitmap {
  width: number;
  height: number;
  closed: boolean;
  close(): void;
}

function bitmap(width: number, height: number): ImageBitmap & FakeBitmap {
  const fake: FakeBitmap = {
    width,
    height,
    closed: false,
    close() {
      fake.closed = true;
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

describe("world bakes (design-system 5.3.4)", () => {
  const globals = globalThis as unknown as Record<string, unknown>;
  afterEach(() => {
    for (const name of ["window", "createImageBitmap"]) Reflect.deleteProperty(globals, name);
  });

  it("shares one bake between concurrent callers of one world", async () => {
    globals.window = { innerWidth: 40, innerHeight: 30 };
    globals.createImageBitmap = async (source: ImageBitmap) => ({ width: source.width, height: source.height, close: () => undefined });
    const place = { kind: "artwork", id: "tokyo" } as const;
    const target = currentWorldTarget();
    const [first, second] = await Promise.all([bakeWorld(place, target), bakeWorld(place, target)]);
    expect(first).toBe(worldKey(place, target));
    expect(second).toBe(first);
    expect(renders.count).toBe(1);
    expect(textures.get(worldKey(place, target, "world-glass"))).not.toBeNull();
  });
});
