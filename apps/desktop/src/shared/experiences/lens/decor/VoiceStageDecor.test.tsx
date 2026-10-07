import { afterEach, describe, expect, it, vi } from "vitest";
import { createArtworkBitmapCache } from "../../../ui/art/artworkBitmapCache";
import { paintStage } from "./VoiceStageDecor";
const deps = vi.hoisted(() => ({ acquire: vi.fn(), bokeh: vi.fn() }));
vi.mock("./aperture", () => ({ acquireApertureBitmap: deps.acquire }));
vi.mock("../art/bokeh", () => ({ STAGE_BOKEH: [], drawBokeh: deps.bokeh }));
const tones = { base: "#D9E3F1", veil: "255,255,255" } as const;
const place = { kind: "catalog", id: "city-copenhagen" } as const;
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((yes) => { resolve = yes; }); return { promise, resolve }; }
function harness(fail = false) {
  const picture = { width: 140, height: 120, close: vi.fn() } as unknown as ImageBitmap;
  const cache = createArtworkBitmapCache({ maxEntries: 0, budgetBytes: 0 });
  deps.acquire.mockReset().mockImplementation(() => cache.acquire("stage", async () => picture));
  deps.bokeh.mockReset();
  let idle!: IdleRequestCallback;
  const entered = deferred<void>();
  vi.stubGlobal("window", { requestIdleCallback: (callback: IdleRequestCallback) => { idle = callback; entered.resolve(); return 1; } });
  const noop = () => undefined;
  const gradient = () => ({ addColorStop: noop });
  const ctx = { filter: "none", fillStyle: "", fillRect: vi.fn(), save: noop, restore: noop,
    translate: noop, scale: noop, createLinearGradient: gradient, createRadialGradient: gradient,
    drawImage: vi.fn((_bitmap: ImageBitmap) => {
      expect(picture.close).not.toHaveBeenCalled();
      expect(ctx.filter).toBe("blur(15.0px) saturate(1.3) brightness(1.08)");
      if (fail) throw new Error("draw failed");
    }) };
  const canvas = { width: 0, height: 0, getContext: () => ctx } as unknown as HTMLCanvasElement;
  return { picture, cache, entered, ctx, canvas, finish: () => idle({ didTimeout: false, timeRemaining: () => 10 }) };
}
afterEach(() => vi.unstubAllGlobals());

describe("Lens stage idle ownership", () => {
  it("keeps a retired aperture alive through idle and closes it only after painting", async () => {
    const h = harness();
    const work = paintStage(h.canvas, place, { w: 100, h: 60 }, 1, tones, () => true);
    await h.entered.promise; h.cache.clear();
    expect(h.picture.close).not.toHaveBeenCalled(); expect(h.cache.bytes()).toBe(140 * 120 * 4);
    h.finish(); await work;
    expect([h.canvas.width, h.canvas.height]).toEqual([50, 30]);
    expect(h.ctx.drawImage).toHaveBeenCalledExactlyOnceWith(h.picture, -45, -45, 140, 120);
    expect(h.picture.close).toHaveBeenCalledTimes(1); expect(h.cache.bytes()).toBe(0);
    expect(deps.bokeh).toHaveBeenCalledTimes(1);
  });
  it("external abort during idle releases the handle but protects the started borrow until finally", async () => {
    const h = harness(), controller = new AbortController();
    const work = paintStage(h.canvas, place, { w: 100, h: 60 }, 1, tones, () => true, controller.signal);
    await h.entered.promise; controller.abort(); h.cache.clear();
    expect(h.picture.close).not.toHaveBeenCalled(); expect(h.ctx.drawImage).not.toHaveBeenCalled();
    h.finish(); await work;
    expect(h.ctx.drawImage).not.toHaveBeenCalled(); expect(deps.bokeh).not.toHaveBeenCalled();
    expect([h.canvas.width, h.canvas.height]).toEqual([0, 0]);
    expect(h.picture.close).toHaveBeenCalledTimes(1);
  });
  it("keeps the existing generation check and releases ownership after a paint exception", async () => {
    const stale = harness(); let current = true;
    const old = paintStage(stale.canvas, place, { w: 100, h: 60 }, 1, tones, () => current);
    await stale.entered.promise; current = false; stale.finish(); await old;
    expect(stale.ctx.drawImage).not.toHaveBeenCalled(); expect(stale.picture.close).toHaveBeenCalledTimes(1);
    const failing = harness(true);
    const work = paintStage(failing.canvas, place, { w: 100, h: 60 }, 1, tones, () => true);
    const result = expect(work).rejects.toThrow("draw failed");
    await failing.entered.promise; failing.finish(); await result;
    expect(failing.picture.close).toHaveBeenCalledTimes(1); expect(failing.cache.bytes()).toBe(0);
  });
});
