import { afterEach, describe, expect, it, vi } from "vitest";

const deps = vi.hoisted(() => ({
  target: { look: "horizon-dark" as const, width: 100, height: 80, dpr: 2 },
  glass: vi.fn(), source: vi.fn(),
}));
vi.mock("../../ui/portal/worldBakeQueue", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../ui/portal/worldBakeQueue")>();
  return { ...actual, currentWorldTarget: () => actual.normalizeWorldTarget(deps.target) };
});
vi.mock("../../ui/portal/effectsClient", () => ({ bake: deps.glass, effects: { bake: deps.glass, supported: async () => false } }));
vi.mock("../../ui/art/artworkDecoder", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../ui/art/artworkDecoder")>();
  return { ...actual, artworkSources: actual.createArtworkDecoder((url: string) => deps.source(url)) };
});
afterEach(() => vi.unstubAllGlobals());

import type { TextureCache } from "../../theme/themePack";
import { createTextureCache } from "../../ui/portal/textureCache";
import { createWorldHandle, retireCanceledSpare } from "../../ui/portal/worldSlots";
import { isCurrentLocalWorldPaint } from "./decor/WorldBackdrop";
import { bakeHorizonWorld, canvasPainted, canvasShows, clearWorldCanvas, horizonKey, paintWorld, worldCanvasGeneration } from "./world";

function bitmap(width: number, height = 20) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap;
}

function canvas() {
  const transfer = vi.fn();
  return { node: { width: 100, height: 20, getContext: () => ({ transferFromImageBitmap: transfer }) } as unknown as HTMLCanvasElement, transfer };
}

describe("Horizon world pixels", () => {
  it("a fulfilled local B paint superseded before its continuation cannot write frost or start a fade", async () => {
    const a = canvas();
    const b = canvas();
    const front = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const back = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const world = createWorldHandle([front, back]);
    const textures = {cloneForRenderer:async () => bitmap(200)} as unknown as TextureCache;
    await paintWorld(a.node, "A", textures);
    expect(isCurrentLocalWorldPaint(world, front, front, a.node, worldCanvasGeneration(a.node))).toBe(true);
    const painting = paintWorld(b.node, "B", textures);
    const generation = worldCanvasGeneration(b.node);
    const frostWrite = vi.fn();
    const startFade = vi.fn();
    const completion = painting.then((painted) => {
      if (painted && isCurrentLocalWorldPaint(world, front, back, b.node, generation)) {
        frostWrite();
        startFade();
      }
    });
    // Its clone transfers first. A newer same-key owner then claims B before the .then subscriber.
    await Promise.resolve();
    expect(b.transfer).toHaveBeenCalledTimes(1);
    const newer = paintWorld(b.node, "B", textures);
    await newer;
    await completion;
    expect(frostWrite).not.toHaveBeenCalled();
    expect(startFade).not.toHaveBeenCalled();
    expect(canvasShows(b.node, "B")).toBe(true);
    const current = worldCanvasGeneration(b.node);
    expect(isCurrentLocalWorldPaint(world, front, back, b.node, current)).toBe(true);
    world.swap();
    expect(isCurrentLocalWorldPaint(world, front, back, b.node, current)).toBe(false);
  });
  it("A→pending local B→cached A retires B's generation before its late clone resolves", async () => {
    const a = canvas();
    const b = canvas();
    const front = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const back = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const world = createWorldHandle([front, back], {clearSpare:() => clearWorldCanvas(b.node)});
    let finish!: (value: ImageBitmap) => void;
    const clone = vi.fn().mockResolvedValueOnce(bitmap(100))
      .mockImplementationOnce(() => new Promise<ImageBitmap>((resolve) => { finish = resolve; }));
    const textures = {cloneForRenderer:clone} as unknown as TextureCache;
    await paintWorld(a.node, "A", textures);
    const pending = paintWorld(b.node, "B", textures);
    const generation = worldCanvasGeneration(b.node);
    expect(canvasShows(a.node, "A")).toBe(true);
    expect(retireCanceledSpare(world, back, () => worldCanvasGeneration(b.node) === generation)).toBe(true);
    const late = bitmap(200);
    finish(late);
    expect(await pending).toBe(false);
    expect(late.close).toHaveBeenCalledTimes(1);
    expect(b.transfer).not.toHaveBeenCalled();
    expect([b.node.width, b.node.height]).toEqual([0, 0]);
    expect(canvasShows(a.node, "A")).toBe(true);
    expect([a.node.width, a.node.height]).toEqual([100, 20]);
  });

  it("a newer same-key B preparation survives the old local cancellation lease", async () => {
    const {node, transfer} = canvas();
    const front = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const back = {setAttribute:vi.fn()} as unknown as HTMLElement;
    const world = createWorldHandle([front, back], {clearSpare:() => clearWorldCanvas(node)});
    const textures = {cloneForRenderer:async () => bitmap(200)} as unknown as TextureCache;
    await paintWorld(node, "B", textures);
    const old = worldCanvasGeneration(node);
    await paintWorld(node, "B", textures);
    expect(retireCanceledSpare(world, back, () => worldCanvasGeneration(node) === old)).toBe(false);
    expect(canvasShows(node, "B")).toBe(true);
    expect([node.width, node.height]).toEqual([200, 20]);
    expect(transfer).toHaveBeenCalledTimes(1);
  });
  it("explicit DPR2 world and frost keys normalize to DPR1.5 without changing CSS framing", () => {
    const target = { look: "horizon-dark", width: 1440, height: 900, dpr: 2 } as const;
    const place = { kind: "catalog", id: "sky-istanbul" } as const;
    for (const kind of ["horizon-world", "horizon-glass"] as const) {
      const key = horizonKey(kind, place, target);
      expect(key).toBe(horizonKey(kind, place, { ...target, dpr: 1.5 }));
      expect(key).toMatch(/@1\.5$/);
      expect(key).not.toBe(horizonKey(kind, place, { ...target, dpr: 1 }));
    }
  });

  it("clearing a canvas invalidates an awaited clone and closes it without transfer", async () => {
    let resolve!: (value: ImageBitmap) => void;
    const pending = new Promise<ImageBitmap>((done) => { resolve = done; });
    const textures = { cloneForRenderer: () => pending } as unknown as TextureCache;
    const { node, transfer } = canvas();
    const paint = paintWorld(node, "old", textures);
    clearWorldCanvas(node);
    const old = bitmap(100);
    resolve(old);
    expect(await paint).toBe(false);
    expect(transfer).not.toHaveBeenCalled();
    expect(old.close).toHaveBeenCalledTimes(1);
    expect([node.width, node.height]).toEqual([0, 0]);
    expect(canvasPainted(node)).toBe(false);
  });

  it("a newer paint wins over a delayed old clone, and a cleared same key paints again", async () => {
    let resolve!: (value: ImageBitmap) => void;
    const old = bitmap(100);
    const newest = bitmap(200);
    const again = bitmap(200);
    const clone = vi.fn()
      .mockImplementationOnce(() => new Promise<ImageBitmap>((done) => { resolve = done; }))
      .mockResolvedValueOnce(newest)
      .mockResolvedValueOnce(again);
    const textures = { cloneForRenderer: clone } as unknown as TextureCache;
    const { node, transfer } = canvas();
    const delayed = paintWorld(node, "old", textures);
    expect(await paintWorld(node, "new", textures)).toBe(true);
    resolve(old);
    expect(await delayed).toBe(false);
    expect(transfer).toHaveBeenCalledExactlyOnceWith(newest);
    expect(old.close).toHaveBeenCalledTimes(1);
    expect(canvasShows(node, "new")).toBe(true);
    clearWorldCanvas(node);
    expect(canvasShows(node, "new")).toBe(false);
    expect(await paintWorld(node, "new", textures)).toBe(true);
    expect(transfer).toHaveBeenLastCalledWith(again);
    expect([node.width, node.height]).toEqual([200, 20]);
    expect(newest.close).not.toHaveBeenCalled();
  });

  it("requesting already-painted A invalidates pending B before the cached A fast path", async () => {
    const a = bitmap(100);
    const b = bitmap(200);
    let finish!: (value: ImageBitmap) => void;
    const clone = vi.fn().mockResolvedValueOnce(a)
      .mockImplementationOnce(() => new Promise<ImageBitmap>((resolve) => { finish = resolve; }));
    const textures = { cloneForRenderer: clone } as unknown as TextureCache;
    const { node, transfer } = canvas();
    expect(await paintWorld(node, "A", textures)).toBe(true);
    const pendingB = paintWorld(node, "B", textures);
    expect(await paintWorld(node, "A", textures)).toBe(true);
    finish(b);
    expect(await pendingB).toBe(false);
    expect(transfer).toHaveBeenCalledExactlyOnceWith(a);
    expect(b.close).toHaveBeenCalledTimes(1);
    expect(canvasShows(node, "A")).toBe(true);
    expect([node.width, node.height]).toEqual([100, 20]);
  });

  it("a renderer failure closes the untransferred clone once", async () => {
    const clone = bitmap(100);
    const node = { width: 100, height: 20, getContext: () => { throw new Error("renderer failed"); } } as unknown as HTMLCanvasElement;
    const textures = { cloneForRenderer: async () => clone } as unknown as TextureCache;
    await expect(paintWorld(node, "A", textures)).rejects.toThrow("renderer failed");
    expect(clone.close).toHaveBeenCalledTimes(1);
    expect(canvasPainted(node)).toBe(false);
  });

  it.each([false, true])("normalizes an explicit bake and keeps its producer pins through frost (target becomes stale: %s)", async (stale) => {
    deps.target.width = 100;
    deps.target.dpr = 2;
    deps.glass.mockReset();
    deps.source.mockReset().mockResolvedValue(Object.assign(bitmap(2944, 1648), { naturalWidth: 2944, naturalHeight: 1648 }));
    const original = bitmap(150);
    vi.stubGlobal("createImageBitmap", vi.fn(async () => original));
    let finish!: (value: ImageBitmap) => void;
    const frost = deferred<void>();
    deps.glass.mockImplementation((recipe: { downscale: number }, inputs: ImageBitmap[]) => {
      if (recipe.downscale === 1) return Promise.resolve(inputs[0]);
      inputs.forEach((input) => input.close());
      frost.resolve();
      return new Promise<ImageBitmap>((resolve) => { finish = resolve; });
    });
    const cache = createTextureCache({ clone: async (source) => bitmap(source.width, source.height) });
    const puts = vi.spyOn(cache, "put");
    const place = { kind: "catalog", id: stale ? "sky-london" : "sky-istanbul" } as const;
    const target = { ...deps.target };
    const key = horizonKey("horizon-world", place, target);
    const glassKey = horizonKey("horizon-glass", place, target);
    const result = bakeHorizonWorld(place, cache, target);
    await frost.promise;
    expect(deps.glass.mock.calls[0][0]).toMatchObject({ downscale: 1, radius: 3 });
    expect(deps.glass.mock.calls[1][0].radius).toBe(5.625);
    cache.put("horizon-dark|pressure", bitmap(10_000, 10_000), { worldGroup: "pressure" });
    expect(cache.get(key)).toBe(original);
    expect(original.close).not.toHaveBeenCalled();
    if (stale) deps.target.width = 101;
    else deps.target.dpr = 3;
    const glass = bitmap(19, 3);
    finish(glass);
    expect(await result).toEqual(stale ? null : { world: key, glass: glassKey });
    expect(puts).toHaveBeenCalledWith(key, original, { worldGroup: key });
    if (stale) {
      expect(glass.close).toHaveBeenCalledTimes(1);
      expect(puts).not.toHaveBeenCalledWith(glassKey, glass, { worldGroup: key });
    } else {
      expect(puts).toHaveBeenCalledWith(glassKey, glass, { worldGroup: key });
    }
    cache.release(key);
    expect(original.close).toHaveBeenCalledTimes(1);
  });
});

describe("Horizon shared source ownership", () => {
  async function artworkBake(stale: boolean) {
    deps.target.width = 100; deps.target.height = 80; deps.target.dpr = 2;
    const master = Object.assign(bitmap(2944, 1648),{naturalWidth:2944,naturalHeight:1648});
    deps.source.mockReset().mockResolvedValue(master);
    const entered = deferred<void>(); const snapshot = deferred<ImageBitmap>();
    const crop = vi.fn((image: ImageBitmap, ...args: unknown[]) => {
      expect(image).toBe(master);
      expect(args[4]).toMatchObject({ resizeWidth: 150, resizeQuality: "high" });
      entered.resolve(); return snapshot.promise;
    });
    vi.stubGlobal("createImageBitmap", crop);
    const glass = bitmap(19, 3);
    deps.glass.mockReset().mockImplementation(async (recipe: { downscale: number }, inputs: ImageBitmap[]) => {
      if (recipe.downscale === 1) return inputs[0];
      inputs.forEach((input) => input.close()); return glass;
    });
    const cache = createTextureCache({ clone: async (source) => bitmap(source.width, source.height) });
    const puts = vi.spyOn(cache, "put");
    const place = { kind: "catalog", id: stale ? "sky-copenhagen" : "sky-istanbul" } as const;
    const target = { ...deps.target };
    const key = horizonKey("horizon-world", place, target);
    const result = bakeHorizonWorld(place, cache, target);
    await entered.promise;
    expect(master.close).not.toHaveBeenCalled();
    expect(puts).not.toHaveBeenCalled();
    if (stale) deps.target.width += 1;
    const output = bitmap(150, 180);
    snapshot.resolve(output);
    const completed = await result;
    expect(master.close).toHaveBeenCalledTimes(1);
    expect(deps.source).toHaveBeenCalledTimes(1);
    expect(puts).not.toHaveBeenCalledWith(expect.anything(), master, expect.anything());
    if (stale) {
      expect(completed).toBeNull();
      expect(output.close).toHaveBeenCalledTimes(1);
      expect(puts).not.toHaveBeenCalled();
      expect(deps.glass).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ downscale: 1 }), expect.anything());
    } else {
      expect(completed?.world).toBe(key);
      expect(puts).toHaveBeenCalledWith(key, output, { worldGroup: key });
      expect(output.close).not.toHaveBeenCalled();
      cache.release(key);
      expect(output.close).toHaveBeenCalledTimes(1);
      if (completed !== null) cache.release(completed.glass);
    }
  }

  it("holds a shared master through async crop and hands only an owned crop to textures", async () => {
    await artworkBake(false);
  });
  it("releases the shared master and closes a stale crop without changing the target guard", async () => {
    await artworkBake(true);
  });
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((yes) => { resolve = yes; });
  return { promise, resolve };
}
