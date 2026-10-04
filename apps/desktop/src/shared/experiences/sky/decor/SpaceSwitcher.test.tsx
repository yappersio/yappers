import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { artworkBitmaps } from "../../../ui/art/artworkBitmapCache";
import { acquireArtworkCrop } from "./SpaceSwitcher";
const source = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("../../../ui/art/artworks", async () => {
  const { createArtworkDecoder } = await import("../../../ui/art/artworkDecoder");
  const decoder = createArtworkDecoder((id: string) => source.load(id));
  return { ARTWORK_SIZE: { w: 2944, h: 1648 }, withArtwork: <T,>(id: string, use: (bitmap: ImageBitmap) => T | Promise<T>) => decoder.withArtwork(id, use) };
});
function bitmap(w: number, h: number) { return { width: w, height: h, close: vi.fn() } as unknown as ImageBitmap; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((yes) => { resolve = yes; }); return { promise, resolve }; }
beforeEach(() => { artworkBitmaps.clear(); source.load.mockReset(); });
afterEach(() => { artworkBitmaps.clear(); vi.unstubAllGlobals(); });

describe("Sky leased window crops", () => {
  it("preserves the CSS framing, bleed and DPR while handing back a small owned output", async () => {
    const master = bitmap(2944, 1648), output = bitmap(100, 88);
    source.load.mockResolvedValue(master);
    const create = vi.fn().mockResolvedValue(output); vi.stubGlobal("createImageBitmap", create);
    const lease = acquireArtworkCrop("tokyo", "window", 42, 42, 8, 2);
    expect(await lease.ready).toBe(output);
    const imageW = 42 * 6.2, imageH = imageW * 1648 / 2944;
    const left = Math.min(0, Math.max(42 - imageW + 8, 21 - .655 * imageW));
    const top = Math.min(0, Math.max(44 - imageH, 21 - .29 * imageH));
    const scale = 2944 / imageW;
    const args = create.mock.calls[0];
    expect(args[0]).toBe(master);
    expect(args[1]).toBeCloseTo(-left * scale, 8);
    expect(args[2]).toBeCloseTo(-top * scale, 8);
    expect(args[3]).toBeCloseTo(50 * scale, 8);
    expect(args[4]).toBeCloseTo(44 * scale, 8);
    expect(args[5]).toEqual({ resizeWidth: 100, resizeHeight: 88, resizeQuality: "high" });
    expect(master.close).toHaveBeenCalledTimes(1);
    expect(output.close).not.toHaveBeenCalled(); lease.release();
  });
  it("shares a crop and keeps a sibling lease alive through cache retirement", async () => {
    const master = bitmap(2944, 1648), output = bitmap(84, 84);
    source.load.mockResolvedValue(master);
    const create = vi.fn().mockResolvedValue(output); vi.stubGlobal("createImageBitmap", create);
    const a = acquireArtworkCrop("istanbul", "peek", 42, 42, 0, 2);
    const b = acquireArtworkCrop("istanbul", "peek", 42, 42, 0, 2);
    await a.ready; await b.ready;
    expect(source.load).toHaveBeenCalledTimes(1); expect(create).toHaveBeenCalledTimes(1);
    a.release(); artworkBitmaps.clear();
    expect(output.close).not.toHaveBeenCalled();
    await b.borrow((held) => expect(held).toBe(output));
    b.release(); expect(output.close).toHaveBeenCalledTimes(1);
  });
  it("closes an abandoned late crop without corrupting a newer same-key crop or its shared source", async () => {
    const master = bitmap(2944, 1648); source.load.mockResolvedValue(master);
    const entered = deferred<void>(), old = deferred<ImageBitmap>(), fresh = deferred<ImageBitmap>();
    const create = vi.fn().mockImplementationOnce(() => { entered.resolve(); return old.promise; })
      .mockImplementationOnce(() => fresh.promise); vi.stubGlobal("createImageBitmap", create);
    const abandoned = acquireArtworkCrop("tokyo", "peek", 42, 42, 0, 1);
    await entered.promise; abandoned.release();
    const replacement = acquireArtworkCrop("tokyo", "peek", 42, 42, 0, 1);
    const current = bitmap(42, 42); fresh.resolve(current); await replacement.ready;
    expect(master.close).not.toHaveBeenCalled();
    const late = bitmap(42, 42); old.resolve(late); await abandoned.ready;
    expect(late.close).toHaveBeenCalledTimes(1); expect(master.close).toHaveBeenCalledTimes(1);
    const again = acquireArtworkCrop("tokyo", "peek", 42, 42, 0, 1);
    expect(await again.ready).toBe(current); expect(create).toHaveBeenCalledTimes(2);
    expect(current.close).not.toHaveBeenCalled(); again.release(); replacement.release();
  });
});
