import { afterEach, describe, expect, it, vi } from "vitest";

import { defocusSnapshot } from "./defocus";

vi.mock("../art/bokeh", () => ({ PORTAL_BOKEH: [], drawBokeh: () => undefined }));
afterEach(() => vi.unstubAllGlobals());

function harness(mode: "success" | "sharp-null" | "output-null" | "throw") {
  const sharp: Array<{ width: number; height: number }> = [];
  const noop = () => undefined;
  const context = { fillRect: noop, save: noop, restore: noop, translate: noop, scale: noop,
    createRadialGradient: () => ({ addColorStop: noop }),
    drawImage: () => { if (mode === "throw") throw new Error("snapshot draw failed"); } };
  class Offscreen {
    constructor(public width: number, public height: number) { sharp.push(this); }
    getContext() { return mode === "sharp-null" ? null : context; }
  }
  vi.stubGlobal("OffscreenCanvas", Offscreen);
  const output = { width: 300, height: 150, getContext: () => mode === "output-null" ? null : context };
  const doc = { defaultView: null, createElement: () => output } as unknown as Document;
  return { sharp, output, doc };
}

describe("Lens defocus scratch", () => {
  it.each(["success", "sharp-null", "output-null"] as const)("releases sharp backing and preserves the returned DOM canvas (%s)", (mode) => {
    const h = harness(mode);
    const result = defocusSnapshot(h.doc, [], "#000", "0,0,0", { w: 800, h: 400 }, 1);
    expect(result).toBe(h.output);
    expect(h.sharp).toHaveLength(1);
    expect(h.sharp[0]).toMatchObject({ width: 0, height: 0 });
    expect(result.width).toBeGreaterThan(0);
    expect(result.height).toBeGreaterThan(0);
  });

  it("releases both owned backings if no output is returned after a draw failure", () => {
    const h = harness("throw");
    expect(() => defocusSnapshot(h.doc, [], "#000", "0,0,0", { w: 800, h: 400 }, 1)).toThrow("snapshot draw failed");
    expect(h.sharp[0]).toMatchObject({ width: 0, height: 0 });
    expect(h.output).toMatchObject({ width: 0, height: 0 });
  });
});
