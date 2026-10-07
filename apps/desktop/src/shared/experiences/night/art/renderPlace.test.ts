import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { derivePlace } from "../../../ui/art/placeModel";
import { paintCatalogRegion, paintDrawnRegion } from "./renderPlace";

const source = vi.hoisted(() => {
  const image = { width: 2944, height: 1648, close: vi.fn() };
  return { image, decode: vi.fn().mockResolvedValue(image), rasterize: vi.fn() };
});
vi.mock("../../../ui/art/catalogImages", async () => {
  const { createArtworkDecoder } = await import("../../../ui/art/artworkDecoder");
  const decoder = createArtworkDecoder((id: string) => source.decode(id));
  return { withCatalogImage: <T>(id: string,_look:string,use: (master: ImageBitmap) => T | Promise<T>) => decoder.withArtwork(id, use) };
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

describe("Night catalog region ownership",()=>{
  it("keeps the returned region live for its consumer and releases the source only after drawing",async()=>{
    const h=harness();const returned=await paintCatalogRegion("city-istanbul",region);
    expect(returned).toBe(h.made[0]);expect([returned.width,returned.height]).toEqual([100,50]);
    expect(h.made).toHaveLength(1);expect(source.decode).toHaveBeenCalledExactlyOnceWith("city-istanbul");expect(source.image.close).toHaveBeenCalledTimes(1);
  });
  it("shares a pending source and allocates only caller-owned regions; no old lights master exists",async()=>{
    const h=harness(),ready=deferred<typeof source.image>();source.decode.mockReturnValueOnce(ready.promise);
    const a=paintCatalogRegion("city-istanbul",region),b=paintCatalogRegion("city-istanbul",region);
    expect(h.made).toHaveLength(2);expect(h.made.every((canvas)=>canvas.width===100&&canvas.height===50)).toBe(true);
    await Promise.resolve();
    expect(source.decode).toHaveBeenCalledTimes(1);expect(source.image.close).not.toHaveBeenCalled();ready.resolve(source.image);
    const outputs=await Promise.all([a,b]);expect(outputs[0]).not.toBe(outputs[1]);expect(source.image.close).toHaveBeenCalledTimes(1);
  });
  it("zeros an unreturned region on a synchronous draw failure",async()=>{
    const h=harness(1);await expect(paintCatalogRegion("abstract-09",region)).rejects.toThrow("draw failed");
    expect(h.made.every((canvas)=>canvas.width===0&&canvas.height===0)).toBe(true);expect(source.image.close).toHaveBeenCalledTimes(1);
  });
  it("passes a decode failure, releases the region, and allows same-source retry",async()=>{
    const h=harness(),failure=new Error("decode failed");source.decode.mockRejectedValueOnce(failure);
    await expect(paintCatalogRegion("abstract-09",region)).rejects.toBe(failure);expect(h.made[0]).toMatchObject({width:0,height:0});
    expect(await paintCatalogRegion("abstract-09",region)).toBe(h.made[1]);expect(source.decode).toHaveBeenCalledTimes(2);expect(source.image.close).toHaveBeenCalledTimes(1);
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
