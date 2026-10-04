import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { derivePlace } from "../../../ui/art/placeModel";
import { paintArtworkRegion, paintDrawnRegion, paintLightsMaster, paintLiteMaster } from "./renderPlace";

const source = vi.hoisted(() => {
  const image = { width: 2944, height: 1648, close: vi.fn() };
  return { image, decode: vi.fn().mockResolvedValue(image), rasterize: vi.fn() };
});
vi.mock("../../../ui/art/artworks", async () => {
  const { createArtworkDecoder } = await import("../../../ui/art/artworkDecoder");
  const decoder = createArtworkDecoder((id: string) => source.decode(id));
  return { withArtwork: <T>(id: string, use: (master: ImageBitmap) => T | Promise<T>) => decoder.withArtwork(id, use) };
});
vi.mock("../../../ui/art/artRaster", () => ({ rasterizeSvg: source.rasterize }));
beforeEach(() => {
  source.image = { width: 2944, height: 1648, close: vi.fn() };
  source.decode.mockReset().mockResolvedValue(source.image);
});
afterEach(() => { vi.unstubAllGlobals(); source.rasterize.mockReset(); });

function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function bitmap() { return { width: 100, height: 50, close: vi.fn() } as unknown as ImageBitmap; }
function harness(failDraw = 0) {
  const made: Array<{ width: number; height: number }> = [];
  let drawCount = 0;
  const noop = () => undefined;
  const gradient = () => ({ addColorStop: noop });
  const ctx = { drawImage: () => { if (++drawCount === failDraw) throw new Error("draw failed"); },
    save: noop, restore: noop, scale: noop, translate: noop, setTransform: noop,
    beginPath: noop, arc: noop, fill: noop, fillRect: noop,
    createLinearGradient: gradient, createRadialGradient: gradient,
    createPattern: () => ({ setTransform: noop }) };
  const svg = () => ({ style: {}, setAttribute: noop, append: noop });
  vi.stubGlobal("document", { getElementById: () => null, body: { append: noop }, createElementNS: svg,
    createElement: () => { const canvas = { width: 0, height: 0, getContext: () => ctx }; made.push(canvas); return canvas; } });
  vi.stubGlobal("DOMMatrix", class { translateSelf() { return this; } });
  return { made };
}
const region = { w: 50, h: 25, dpr: 2, art: { left: 0, top: 0, width: 50, height: 25 } };

describe("Night owned scratch backings", () => {
  it.each([
    ["lite", false], ["lite", true], ["lights", false], ["lights", true],
  ] as const)("retains every %s master surface through deferred snapshot (failure=%s)", async (kind, fail) => {
    const h = harness(), entered = deferred<void>(), snapshot = deferred<ImageBitmap>(), output = bitmap();
    vi.stubGlobal("createImageBitmap", () => { entered.resolve(); return snapshot.promise; });
    const task = kind === "lite" ? paintLiteMaster("tokyo") : paintLightsMaster("tokyo");
    const completion = fail ? expect(task).rejects.toThrow("snapshot failed") : expect(task).resolves.toBe(output);
    await entered.promise;
    expect(h.made).toHaveLength(kind === "lite" ? 1 : 2);
    expect(h.made.every(canvas => canvas.width > 0 && canvas.height > 0)).toBe(true);
    expect(source.image.close).not.toHaveBeenCalled();
    if (fail) snapshot.reject(new Error("snapshot failed")); else snapshot.resolve(output);
    await completion;
    expect(h.made.every(canvas => canvas.width === 0 && canvas.height === 0)).toBe(true);
    expect(source.image).toMatchObject({ width: 2944, height: 1648 });
    expect(source.image.close).toHaveBeenCalledTimes(1);
    expect(output.close).not.toHaveBeenCalled();
  });

  it("keeps a returned artwork region and borrowed masters alive, releasing only the temporary light layer", () => {
    const h = harness(), lite = bitmap(), lights = bitmap();
    const returned = paintArtworkRegion("tokyo", { lite, lights }, region);
    expect(returned).toBe(h.made[0]);
    expect([returned.width, returned.height]).toEqual([100, 50]);
    expect(h.made[1]).toMatchObject({ width: 0, height: 0 });
    // Tiny reusable window-grid tiles have their own persistent lifetime; they are not bake scratch.
    expect(h.made.slice(2).map(canvas => [canvas.width, canvas.height])).toEqual([[1, 4], [3, 1]]);
    expect(lite.close).not.toHaveBeenCalled();
    expect(lights.close).not.toHaveBeenCalled();
  });

  it("releases an unreturned region and light scratch on failure without closing borrowed masters", () => {
    const h = harness(3), lite = bitmap(), lights = bitmap();
    expect(() => paintArtworkRegion("tokyo", { lite, lights }, region)).toThrow("draw failed");
    expect(h.made.every(canvas => canvas.width === 0 && canvas.height === 0)).toBe(true);
    expect(lite.close).not.toHaveBeenCalled();
    expect(lights.close).not.toHaveBeenCalled();
  });

  it.each([false, true])("closes its drawn-city bitmap while preserving only a successful returned canvas (failure=%s)", async (fail) => {
    const h = harness(fail ? 1 : 0), city = bitmap();
    source.rasterize.mockResolvedValue(city);
    const model = derivePlace({ kind: "generated", seed: "scratch-test", variant: 0 });
    const task = paintDrawnRegion(model, false, region);
    if (fail) await expect(task).rejects.toThrow("draw failed");
    else {
      const returned = await task;
      expect(returned).toBe(h.made[0]);
      expect([returned.width, returned.height]).toEqual([100, 50]);
    }
    expect(city.close).toHaveBeenCalledTimes(1);
    if (fail) expect(h.made[0]).toMatchObject({ width: 0, height: 0 });
  });
});

describe("Night shared source ownership", () => {
  it("shares lite/lights decoding and keeps their source through both pending snapshots", async () => {
    const h = harness();
    const firstEntered = deferred<void>(); const secondEntered = deferred<void>();
    const first = deferred<ImageBitmap>(); const second = deferred<ImageBitmap>();
    let snapshots = 0;
    vi.stubGlobal("createImageBitmap", () => {
      snapshots += 1;
      if (snapshots === 1) { firstEntered.resolve(); return first.promise; }
      secondEntered.resolve(); return second.promise;
    });
    const lite = paintLiteMaster("tokyo"); const lights = paintLightsMaster("tokyo");
    const failed = expect(lite).rejects.toThrow("lite snapshot failed");
    await Promise.all([firstEntered.promise, secondEntered.promise]);
    expect(source.decode).toHaveBeenCalledExactlyOnceWith("tokyo");
    expect(source.image.close).not.toHaveBeenCalled();
    expect(h.made).toHaveLength(3);
    first.reject(new Error("lite snapshot failed"));
    await failed;
    expect(source.image.close).not.toHaveBeenCalled();
    expect(h.made.filter((canvas) => canvas.width > 0)).toHaveLength(2);
    const ownedLights = bitmap(); second.resolve(ownedLights);
    expect(await lights).toBe(ownedLights);
    expect(source.image.close).toHaveBeenCalledTimes(1);
    expect(h.made.every((canvas) => canvas.width === 0 && canvas.height === 0)).toBe(true);
    expect(ownedLights.close).not.toHaveBeenCalled();
  });

  it("releases both scratch and the shared source on a synchronous grade draw failure", async () => {
    const h = harness(1);
    const snapshot = vi.fn(); vi.stubGlobal("createImageBitmap", snapshot);
    await expect(paintLightsMaster("istanbul")).rejects.toThrow("draw failed");
    expect(snapshot).not.toHaveBeenCalled();
    expect(source.image.close).toHaveBeenCalledTimes(1);
    expect(h.made.every((canvas) => canvas.width === 0 && canvas.height === 0)).toBe(true);
  });

  it("passes original decode failure without allocating scratch and retries the same source", async () => {
    const h = harness(); const failure = new Error("decode failed");
    source.decode.mockRejectedValueOnce(failure);
    await expect(paintLiteMaster("istanbul")).rejects.toBe(failure);
    expect(h.made).toHaveLength(0);
    expect(source.image.close).not.toHaveBeenCalled();
    const output = bitmap(); vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValue(output));
    expect(await paintLiteMaster("istanbul")).toBe(output);
    expect(source.decode).toHaveBeenCalledTimes(2);
    expect(source.image.close).toHaveBeenCalledTimes(1);
    expect(output.close).not.toHaveBeenCalled();
  });
});
