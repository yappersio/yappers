import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const deps = vi.hoisted(() => ({
  effective: { look: "sky-light" as "sky-light" | "sky-dark", dpr: 2 },
  raster: vi.fn(), glass: vi.fn(), encode: vi.fn(), quiet: vi.fn(),
}));

vi.mock("../../theme/applyAppearance", () => ({ appliedAppearanceStore: { getState: () => ({ effective: deps.effective }) } }));
vi.mock("../art/catalogImages", () => ({ catalogBitmap: deps.raster }));
vi.mock("./effectsClient", () => ({ effects: { supported: async () => true, bake: deps.glass, encode: deps.encode } }));
vi.mock("./artCacheDb", () => ({ artCacheDb: { get: async () => null, put: async () => undefined } }));
vi.mock("./appQuiet", () => ({ requestQuietIdle: deps.quiet }));

import { placeKey } from "../art/placeModel";
import { textures } from "./textureCache";
import { bakeWorld, currentWorldTarget, normalizeWorldTarget, queueWorldBakes, windowSizeStore, worldDpr, worldKey } from "./worldBakeQueue";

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
    const place = { kind: "catalog", id: "sky-istanbul" } as const;
    expect(worldKey(place, raw)).toBe(`sky-light|world|${placeKey(place)}|150x120@1.5`);
    expect(worldKey(place, raw)).toBe(worldKey(place, normalized));
    expect([worldDpr(1), worldDpr(1.25), worldDpr(1.5), worldDpr(3)]).toEqual([1, 1.25, 1.5, 1.5]);
    expect([worldDpr(0), worldDpr(-1), worldDpr(NaN), worldDpr(Infinity)]).toEqual([1, 1, 1, 1]);
  });

  it("keeps the producer world alive through awaited glass under cache pressure, then releases pins", async () => {
    const place = { kind: "catalog", id: "sky-rome" } as const;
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
    const key = `sky-light|world|${placeKey(place)}|150x120@1.5`;
    // The world is softened once at decode: 2 CSS px at the world's 1.5 pixel ratio.
    expect(deps.raster).toHaveBeenCalledWith("sky-rome", 150, 120, 3);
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
    expect(puts).toHaveBeenCalledWith(`sky-light|world-glass|${placeKey(place)}|150x120@1.5`, glass, { worldGroup: key });
    textures.release(key);
    expect(original.close).toHaveBeenCalledTimes(1);
  });

  it("drops a world whose CSS viewport changed while its decode was pending", async () => {
    const place = { kind: "catalog", id: "night-paris" } as const;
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

  it("the idle queue normalizes explicit targets and bakes the shown world once", async () => {
    const place = { kind: "catalog", id: "pixel-rome" } as const;
    const output = bitmap(150, 120);
    deps.raster.mockResolvedValue(output);
    deps.glass.mockImplementation(async (_recipe, inputs: ImageBitmap[]) => { inputs.forEach((input) => input.close()); return bitmap(19, 15); });
    queueWorldBakes([place, place], { look: "sky-light", width: 100, height: 80, dpr: 2 });
    expect(deps.quiet).toHaveBeenCalledTimes(1);
    // A slice with too little time left waits for the next one; the next bakes.
    deps.quiet.mock.calls[0][0]({ didTimeout: false, timeRemaining: () => 1 });
    expect(deps.raster).not.toHaveBeenCalled();
    expect(deps.quiet).toHaveBeenCalledTimes(2);
    deps.quiet.mock.calls[1][0]({ didTimeout: false, timeRemaining: () => 10 });
    await drain();
    expect(deps.raster).toHaveBeenCalledTimes(1);
    expect(deps.raster).toHaveBeenCalledWith("pixel-rome", 150, 120, 3);
    expect(textures.get(`sky-light|world|${placeKey(place)}|150x120@1.5`)).toBe(output);
  });
});

it("retains a usable world through a zero-size hide and rereads a shown viewport without a resize", () => {
  vi.useFakeTimers();
  const win = Object.assign(new EventTarget(), { innerWidth: 1280, innerHeight: 720, setTimeout, clearTimeout });
  const doc = Object.assign(new EventTarget(), {
    hidden: false, hasFocus: () => true, documentElement: { hasAttribute: () => false },
  });
  vi.stubGlobal("window", win);
  vi.stubGlobal("document", doc);
  vi.stubGlobal("MutationObserver", class { observe() {} disconnect() {} });
  const initial = windowSizeStore.getSnapshot();
  const changed = vi.fn();
  const stop = windowSizeStore.subscribe(changed);
  try {
    doc.hidden = true;
    win.innerWidth = win.innerHeight = 0;
    win.dispatchEvent(new Event("resize"));
    vi.advanceTimersByTime(200);
    expect(windowSizeStore.getSnapshot()).toBe(initial);
    expect(changed).not.toHaveBeenCalled();
    win.innerWidth = 1024;
    win.innerHeight = 600;
    doc.hidden = false;
    doc.dispatchEvent(new Event("visibilitychange"));
    expect(windowSizeStore.getSnapshot()).toEqual({ width: 1024, height: 600 });
    expect(changed).toHaveBeenCalledOnce();
  } finally {
    stop();
    vi.useRealTimers();
  }
});
