import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const deps = vi.hoisted(() => ({
  effective: { look: "sky-light" as "sky-light" | "sky-dark", dpr: 2 },
  raster: vi.fn(), glass: vi.fn(), encode: vi.fn(), quiet: vi.fn(),
}));

vi.mock("../../theme/applyAppearance", () => ({ appliedAppearanceStore: { getState: () => ({ effective: deps.effective }) } }));
vi.mock("../../theme/packRegistry", () => ({
  getThemePack: () => ({ artVersion: 1 }),
  loadPackKits: async () => ({ art: { renderPlace: () => "<svg/>" } }),
}));
vi.mock("../art/artRaster", () => ({ rasterizeSvg: deps.raster }));
vi.mock("./effectsClient", () => ({ effects: { bake: deps.glass, encode: deps.encode } }));
vi.mock("./artCacheDb", () => ({ artCacheDb: { get: async () => null, put: async () => undefined } }));
vi.mock("./appQuiet", () => ({ requestQuietIdle: deps.quiet }));

import { textures } from "./textureCache";
import { bakeWorld, currentWorldTarget, normalizeWorldTarget, queueWorldBakes, worldDpr, worldKey } from "./worldBakeQueue";

function bitmap(width: number, height: number) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap;
}

async function drain() {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
}

beforeEach(() => {
  deps.effective.look = "sky-light";
  deps.effective.dpr = 2;
  deps.raster.mockReset();
  deps.glass.mockReset();
  deps.quiet.mockReset();
  deps.encode.mockImplementation(async (value: ImageBitmap) => { value.close(); return new Blob(); });
  vi.stubGlobal("window", { innerWidth: 100, innerHeight: 80 });
  vi.stubGlobal("createImageBitmap", vi.fn(async (value: ImageBitmap) => bitmap(value.width, value.height)));
  textures.releaseExcept("relay-dark");
});

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe("world-only pixel target", () => {
  it("normalizes current and explicit keys idempotently, without changing global DPR or CSS size", () => {
    const raw = { look: "sky-light", width: 100, height: 80, dpr: 2 } as const;
    const normalized = normalizeWorldTarget(raw);
    expect(normalized).toEqual({ look: "sky-light", width: 100, height: 80, dpr: 1.5 });
    expect(normalizeWorldTarget(normalized)).toBe(normalized);
    expect(raw.dpr).toBe(2);
    expect(deps.effective.dpr).toBe(2);
    expect(currentWorldTarget()).toEqual(normalized);
    const place = { kind: "generated", seed: "normalized", variant: 0 } as const;
    expect(worldKey(place, raw)).toBe("sky-light|world|gen:normalized:0@1|150x120@1.5");
    expect(worldKey(place, raw)).toBe(worldKey(place, normalized));
    expect([worldDpr(1), worldDpr(1.25), worldDpr(1.5), worldDpr(3)]).toEqual([1, 1.25, 1.5, 1.5]);
    expect([worldDpr(0), worldDpr(-1), worldDpr(NaN), worldDpr(Infinity)]).toEqual([1, 1, 1, 1]);
  });

  it("keeps the producer world alive through awaited glass under cache pressure, then releases pins", async () => {
    const place = { kind: "generated", seed: "producer", variant: 0 } as const;
    const original = bitmap(150, 120);
    deps.raster.mockResolvedValue(original);
    let finish!: (value: ImageBitmap) => void;
    deps.glass.mockImplementation((_recipe, inputs: ImageBitmap[]) => {
      inputs.forEach((input) => input.close());
      return new Promise<ImageBitmap>((resolve) => { finish = resolve; });
    });
    const puts = vi.spyOn(textures, "put");
    const result = bakeWorld(place, { look: "sky-light", width: 100, height: 80, dpr: 2 });
    await drain();
    const key = "sky-light|world|gen:producer:0@1|150x120@1.5";
    expect(deps.raster).toHaveBeenCalledWith("<svg/>", 150, 120);
    expect(deps.glass).toHaveBeenCalledTimes(1);
    const pressure = bitmap(10_000, 10_000);
    textures.put("sky-light|pressure", pressure, { worldGroup: "pressure" });
    expect(textures.get(key)).toBe(original);
    expect(original.close).not.toHaveBeenCalled();
    // A raw DPR change above the world ceiling does not make this same-pixel result stale.
    deps.effective.dpr = 3;
    const glass = bitmap(19, 15);
    finish(glass);
    expect(await result).toBe(key);
    expect(puts).toHaveBeenCalledWith(key, original, { worldGroup: key });
    expect(puts).toHaveBeenCalledWith("sky-light|world-glass|gen:producer:0@1|150x120@1.5", glass, { worldGroup: key });
    textures.release(key);
    expect(original.close).toHaveBeenCalledTimes(1);
  });

  it("drops a world whose CSS viewport changed while rasterization was pending", async () => {
    const place = { kind: "generated", seed: "stale", variant: 0 } as const;
    let finish!: (value: ImageBitmap) => void;
    deps.raster.mockImplementation(() => new Promise<ImageBitmap>((resolve) => { finish = resolve; }));
    const result = bakeWorld(place, { look: "sky-light", width: 100, height: 80, dpr: 2 });
    await drain();
    vi.stubGlobal("window", { innerWidth: 101, innerHeight: 80 });
    const stale = bitmap(150, 120);
    finish(stale);
    expect(await result).toBeNull();
    expect(stale.close).toHaveBeenCalledTimes(1);
    expect(deps.glass).not.toHaveBeenCalled();
  });

  it("the stored idle queue normalizes explicit targets before rendering and encoding", async () => {
    const place = { kind: "generated", seed: "queued", variant: 0 } as const;
    const output = bitmap(150, 120);
    deps.raster.mockResolvedValue(output);
    queueWorldBakes([place], { look: "sky-light", width: 100, height: 80, dpr: 2 }, "stored");
    expect(deps.quiet).toHaveBeenCalledTimes(1);
    deps.quiet.mock.calls[0][0]();
    await drain();
    expect(deps.raster).toHaveBeenCalledWith("<svg/>", 150, 120);
    expect(deps.encode).toHaveBeenCalledWith(output);
    expect(output.close).toHaveBeenCalledTimes(1);
  });
});
