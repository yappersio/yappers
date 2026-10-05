import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { artworkBitmaps, InactiveBitmapLeaseError } from "../../../ui/art/artworkBitmapCache";
import { acquireApertureBitmap, paintAperture, softFilter } from "./aperture";
const source = vi.hoisted(() => ({ load: vi.fn(), raster: vi.fn(), scene: vi.fn() }));
vi.mock("../../../ui/art/catalogImages", async () => {
  const { createArtworkDecoder } = await import("../../../ui/art/artworkDecoder");
  const decoder = createArtworkDecoder((id: string) => source.load(id));
  return { withCatalogImage: <T,>(id: string, _look:string,use: (bitmap: ImageBitmap) => T | Promise<T>) => decoder.withArtwork(id, use) };
});
vi.mock("../../../ui/art/artRaster", () => ({ rasterizeSvg: source.raster }));
vi.mock("../art/renderPlace", () => ({ sceneSvg: source.scene }));
function bitmap(w = 96, h = 48) { return { width: w, height: h,naturalWidth:w,naturalHeight:h, close: vi.fn() } as unknown as ImageBitmap; }
beforeEach(() => { artworkBitmaps.clear(); source.load.mockReset(); source.raster.mockReset(); source.scene.mockReset().mockReturnValue("<svg/>"); });
afterEach(() => { artworkBitmaps.clear(); vi.unstubAllGlobals(); });

describe("Lens leased apertures", () => {
  it("preserves artwork focal crop, output DPR and soft painting without transferring a cache original", async () => {
    const master = bitmap(2944, 1648), output = bitmap(); source.load.mockResolvedValue(master);
    const create = vi.fn().mockResolvedValue(output); vi.stubGlobal("createImageBitmap", create);
    const lease = acquireApertureBitmap({ kind: "catalog", id: "city-copenhagen" }, 48, 24, 72, [.6, .4], 2);
    await lease.ready;
    const imageW = 72, imageH = 72 * 1648 / 2944;
    const left = Math.min(0, Math.max(48 - imageW, 24 - .6 * imageW));
    const top = Math.min(0, Math.max(24 - imageH, 12 - .4 * imageH));
    const args = create.mock.calls[0];
    expect(args[0]).toBe(master);
    expect(args[1]).toBeCloseTo(-left / imageW * 2944, 8);
    expect(args[2]).toBeCloseTo(-top / imageH * 1648, 8);
    expect(args[3]).toBeCloseTo(48 / imageW * 2944, 8);
    expect(args[4]).toBeCloseTo(24 / imageH * 1648, 8);
    expect(args[5]).toEqual({ resizeWidth: 96, resizeHeight: 48, resizeQuality: "high" });
    const draw = vi.fn(); const ctx = { filter: "none", clearRect: vi.fn(), drawImage: draw };
    const canvas = { width: 0, height: 0, getContext: () => ctx } as unknown as HTMLCanvasElement;
    await lease.borrow((held) => paintAperture(canvas, held, softFilter(2)));
    expect(draw).toHaveBeenCalledExactlyOnceWith(output, 0, 0);
    expect(ctx.filter).toBe("none"); expect([canvas.width, canvas.height]).toEqual([96, 48]);
    expect(master.close).toHaveBeenCalledTimes(1); expect(output.close).not.toHaveBeenCalled(); lease.release();
  });
  it("keeps generated scenes sized and framed while acquiring no full image", async () => {
    const output = bitmap(); source.raster.mockResolvedValue(output);
    const lease = acquireApertureBitmap({ kind: "generated", seed: "p5", variant: 0 }, 48, 24, 72, [.6, .4], 2);
    expect(await lease.ready).toBe(output);
    expect(source.raster).toHaveBeenCalledExactlyOnceWith("<svg/>", 96, 48);
    expect(source.scene.mock.calls[0][1]).toEqual({ w: 96, h: 48 });
    expect(source.load).not.toHaveBeenCalled(); lease.release();
  });
  it("blocks adoption from fulfilled ready after external release and protects a live sibling", async () => {
    const output = bitmap(); source.raster.mockResolvedValue(output);
    const place = { kind: "generated", seed: "lease", variant: 0 } as const;
    const a = acquireApertureBitmap(place, 48, 24, 72, [.6, .4], 2);
    const b = acquireApertureBitmap(place, 48, 24, 72, [.6, .4], 2);
    await a.ready; a.release(); artworkBitmaps.clear();
    await expect(a.ready).resolves.toBe(output);
    const draw = vi.fn(); await expect(a.borrow(draw)).rejects.toBeInstanceOf(InactiveBitmapLeaseError);
    expect(draw).not.toHaveBeenCalled(); expect(output.close).not.toHaveBeenCalled();
    await b.borrow((held) => expect(held).toBe(output)); b.release();
    expect(output.close).toHaveBeenCalledTimes(1);
  });
});
