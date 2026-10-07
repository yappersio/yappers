import { afterEach, describe, expect, it, vi } from "vitest";

import type { TextureCache } from "../../../theme/themePack";
import { engravedBarrel, ensureLensTexture, ensurePortalPicture } from "./textures";

const source = vi.hoisted(() => ({ bitmap: vi.fn() }));
vi.mock("../../../ui/art/catalogImages", () => ({ catalogBitmap: source.bitmap }));
vi.mock("../../../ui/art/artRaster", () => ({ rasterizeSvg: source.bitmap }));
afterEach(() => { vi.unstubAllGlobals(); source.bitmap.mockReset(); });

function context(draw = vi.fn()) {
  const noop = () => undefined;
  const gradient = () => ({ addColorStop: noop });
  return { drawImage: draw, scale: noop, translate: noop, rotate: noop, save: noop, restore: noop,
    beginPath: noop, closePath: noop, moveTo: noop, lineTo: noop, arc: noop, ellipse: noop, rect: noop,
    fill: noop, stroke: noop, clip: noop, fillRect: noop, strokeRect: noop, setTransform: noop,
    createConicGradient: gradient, createRadialGradient: gradient, createLinearGradient: gradient,
    measureText: () => ({ width: 5 }), fillText: noop };
}
function bitmap(width = 80, height = 40) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap;
}
function harness(failDraw = false) {
  const made: FakeCanvas[] = [], outputs: ImageBitmap[] = [];
  class FakeCanvas {
    constructor(public width: number, public height: number) { made.push(this); }
    getContext() { return context(vi.fn(() => { if (failDraw) throw new Error("draw failed"); })); }
    transferToImageBitmap() { const result = bitmap(this.width, this.height); outputs.push(result); return result; }
  }
  vi.stubGlobal("OffscreenCanvas", FakeCanvas);
  const stored = new Map<string, ImageBitmap>();
  const textures = { has: (key: string) => stored.has(key), get: (key: string) => stored.get(key) ?? null,
    put: (key: string, image: ImageBitmap) => { stored.set(key, image); } } as unknown as TextureCache;
  return { made, outputs, stored, textures };
}

describe("Lens scratch backings", () => {
  it("releases glass and coating scratch after transfer while retaining the cache-owned result", () => {
    const h = harness();
    const key = ensureLensTexture("lens-glass", "lens-light", 2, h.textures);
    expect(h.made).toHaveLength(2);
    expect(h.made.map(canvas => [canvas.width, canvas.height])).toEqual([[0, 0], [0, 0]]);
    expect(h.outputs[0].close).toHaveBeenCalledTimes(1);
    expect(h.stored.get(key)).toBe(h.outputs[1]);
    expect(h.outputs[1].close).not.toHaveBeenCalled();
    expect(h.outputs[1].width).toBeGreaterThan(0);
  });

  it.each([false, true])("releases portal blur scratch and only unadopted source images (failure=%s)", async (fail) => {
    const h = harness(fail), input = bitmap();
    source.bitmap.mockResolvedValue(input);
    const key = await ensurePortalPicture({ kind: "catalog", id: "city-copenhagen" }, "lens-light", 80, 2, 1, h.textures);
    expect(h.made).toHaveLength(1);
    expect(h.made[0]).toMatchObject({ width: 0, height: 0 });
    if (fail) {
      expect(key).toBeNull();
      expect(input.close).toHaveBeenCalledTimes(1);
      expect(h.stored.size).toBe(0);
    } else {
      expect(key).not.toBeNull();
      expect(h.stored.get(key!)).toBe(input);
      expect(h.stored.size).toBe(2);
      expect(input.close).not.toHaveBeenCalled();
      expect(h.outputs[0].close).not.toHaveBeenCalled();
    }
  });

  it("keeps a returned engraved canvas live and leaves its borrowed cached barrel open", () => {
    const h = harness(), borrowed = bitmap();
    h.stored.set("barrel", borrowed);
    const attrs = new Map<string, string>();
    const canvas = { width: 0, height: 0, dataset: {} as Record<string, string>, style: {},
      getContext: () => context(),
      getAttribute: (name: string) => name === "data-part" ? canvas.dataset.part ?? null : attrs.get(name) ?? null,
      setAttribute: (name: string, value: string) => { attrs.set(name, value); },
      removeAttribute: (name: string) => { attrs.delete(name); } };
    const doc = { createElement: () => canvas } as unknown as Document;
    const returned = engravedBarrel(doc, "TOKYO", "barrel", h.textures, { w: 80, h: 40, x: 0, y: 0 });
    expect(returned).toBe(canvas);
    expect([returned.width, returned.height]).toEqual([80, 40]);
    expect(borrowed.close).not.toHaveBeenCalled();
  });
});
