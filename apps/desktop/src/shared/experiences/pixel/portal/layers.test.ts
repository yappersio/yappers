import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const deps = vi.hoisted(() => ({
  source: vi.fn(), quiet: vi.fn(), put: vi.fn(), pictures: new Map<string, ImageBitmap>(),
}));
vi.mock("../../../ui/art/artworks", async () => {
  const { createArtworkDecoder } = await import("../../../ui/art/artworkDecoder");
  const decoder = createArtworkDecoder((id: string) => deps.source(id));
  return { ARTWORK_SIZE: { w: 2944, h: 1648 },
    withArtwork: <T>(id: string, use: (master: ImageBitmap) => T | Promise<T>) => decoder.withArtwork(id, use) };
});
vi.mock("../../../ui/portal/appQuiet", () => ({ requestQuietIdle: deps.quiet }));
vi.mock("../../../ui/portal/textureCache", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../ui/portal/textureCache")>();
  return { ...actual, textures: { has: (key: string) => deps.pictures.has(key), put: deps.put } };
});

import { bakePicture, pictureKey, warmPictures } from "./layers";

function bitmap(width = 2944, height = 1648) {
  return { width, height, close: vi.fn() } as ImageBitmap & { close: ReturnType<typeof vi.fn> };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((yes) => { resolve = yes; });
  return { promise, resolve };
}
const area = { x: 0, y: 84, w: 240, h: 136 };
const place = { kind: "artwork", id: "tokyo" } as const;

beforeEach(() => {
  deps.pictures.clear();
  deps.source.mockReset(); deps.quiet.mockReset();
  deps.put.mockReset().mockImplementation((key: string, owned: ImageBitmap) => deps.pictures.set(key, owned));
});
afterEach(() => vi.unstubAllGlobals());

describe("Pixel portal shared source ownership", () => {
  it("keeps original-resolution crop arguments and transfers only the owned snapshot to textures", async () => {
    const master = bitmap(); deps.source.mockResolvedValue(master);
    const entered = deferred<void>(); const snapshot = deferred<ImageBitmap>();
    const create = vi.fn((source: ImageBitmap, ...args: number[]) => {
      expect(source).toBe(master);
      // Four crop coordinates, no resize options: the mosaic worker keeps the
      // original source resolution and performs its existing scaling itself.
      expect(args).toHaveLength(4);
      expect(args.every(Number.isFinite)).toBe(true);
      expect(args[2]).toBeGreaterThan(240);
      entered.resolve(); return snapshot.promise;
    });
    vi.stubGlobal("createImageBitmap", create);
    const work = bakePicture(place, area, "pixel-dark", 2);
    const duplicate = bakePicture(place, area, "pixel-dark", 2);
    expect(duplicate).toBe(work);
    await entered.promise;
    expect(master.close).not.toHaveBeenCalled();
    expect(deps.put).not.toHaveBeenCalled();
    const owned = bitmap(1200, 680); snapshot.resolve(owned);
    const result = await work;
    expect(result).toMatchObject({ mode: "picture", spanW: 240, spanH: 136 });
    expect(deps.source).toHaveBeenCalledExactlyOnceWith("tokyo");
    expect(master.close).toHaveBeenCalledTimes(1);
    expect(deps.put).toHaveBeenCalledExactlyOnceWith(pictureKey(place, area, "pixel-dark", 2), owned);
    expect(owned.close).not.toHaveBeenCalled();
    expect(create).toHaveBeenCalledTimes(1);
  });

  it("returns a cached crop without decoding a full source again", async () => {
    const key = pictureKey(place, area, "pixel-dark", 1);
    deps.pictures.set(key, bitmap());
    expect(await bakePicture(place, area, "pixel-dark", 2)).toMatchObject({ key, mode: "picture" });
    expect(deps.source).not.toHaveBeenCalled(); expect(deps.put).not.toHaveBeenCalled();
  });

  it("keeps null-on-failure and allows exact same-key retry without leaking the source", async () => {
    const failure = new Error("decode failed"); deps.source.mockRejectedValueOnce(failure);
    expect(await bakePicture(place, area, "pixel-dark", 1)).toBeNull();
    expect(deps.put).not.toHaveBeenCalled();
    const master = bitmap(); const owned = bitmap(1200, 680);
    deps.source.mockResolvedValue(master);
    vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValue(owned));
    expect(await bakePicture(place, area, "pixel-dark", 1)).toMatchObject({ mode: "picture" });
    expect(deps.source).toHaveBeenCalledTimes(2);
    expect(master.close).toHaveBeenCalledTimes(1);
    expect(owned.close).not.toHaveBeenCalled();
  });

  it("preserves the tiny generated-grid path without acquiring any image source", async () => {
    vi.stubGlobal("ImageData", class { constructor(public data: Uint8ClampedArray, public width: number, public height: number) {} });
    const owned = bitmap(10, 6);
    const create = vi.fn().mockResolvedValue(owned); vi.stubGlobal("createImageBitmap", create);
    expect(await bakePicture({ kind: "generated", seed: "p5-grid", variant: 0 }, area, "pixel-dark", 2))
      .toMatchObject({ mode: "grid", spanW: 240, spanH: 144 });
    expect(create.mock.calls[0]).toHaveLength(1);
    expect(create.mock.calls[0]?.[0]).toMatchObject({ width: 10, height: 6 });
    expect(deps.source).not.toHaveBeenCalled();
  });

  it("stops future idle work on cancellation while an already started snapshot finishes safely", async () => {
    const idle: Array<() => void> = [];
    const cancelIdle = vi.fn();
    deps.quiet.mockImplementation((next: () => void) => { idle.push(next); return cancelIdle; });
    const master = bitmap(); deps.source.mockResolvedValue(master);
    const entered = deferred<void>(); const snapshot = deferred<ImageBitmap>();
    vi.stubGlobal("createImageBitmap", () => { entered.resolve(); return snapshot.promise; });
    const cancel = warmPictures([place, { kind: "artwork", id: "istanbul" }], 84,
      { width: 240, height: 220 }, "pixel-dark", 2);
    idle[0]?.();
    const running = bakePicture(place, area, "pixel-dark", 2);
    await entered.promise;
    cancel();
    expect(cancelIdle).toHaveBeenCalledTimes(1);
    expect(master.close).not.toHaveBeenCalled();
    const owned = bitmap(1200, 680); snapshot.resolve(owned);
    await running;
    expect(deps.quiet).toHaveBeenCalledTimes(1);
    expect(master.close).toHaveBeenCalledTimes(1);
    expect(owned.close).not.toHaveBeenCalled();
  });
});
