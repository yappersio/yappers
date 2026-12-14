import { describe, expect, it } from "vitest";

import { bakeInputCount, bakeSize, parseHex, runBake, validateRecipe, type BakeRecipe, type BakeSurface } from "./bakeRecipes";

interface Recorded {
  width: number;
  height: number;
  calls: Array<[string, ...unknown[]]>;
  state: Record<string, unknown>;
  pixels: Uint8ClampedArray | null;
  /** The surface's canvas object, as other surfaces receive it in drawImage. */
  canvasRef: BakeSurface["canvas"];
}

/** A surface that records every drawing call; `getImageData` returns a fixed grey ramp. */
function recorder(): { surfaces: Recorded[]; factory: (width: number, height: number) => BakeSurface } {
  const surfaces: Recorded[] = [];
  const factory = (width: number, height: number): BakeSurface => {
    const canvasRef = { width, height } as BakeSurface["canvas"];
    const record: Recorded = { width, height, calls: [], state: {}, pixels: null, canvasRef };
    surfaces.push(record);
    const log =
      (name: string) =>
      (...args: unknown[]) => {
        record.calls.push([name, ...args]);
      };
    const ctx = new Proxy(record.state, {
      get(target, property: string) {
        if (property === "createConicGradient") return () => ({ addColorStop: log("stop") });
        if (property === "createImageData") {
          return (w: number, h: number) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) });
        }
        if (property === "getImageData") {
          return (_x: number, _y: number, w: number, h: number) => {
            const data = new Uint8ClampedArray(w * h * 4);
            for (let index = 0; index < w * h; index += 1) {
              const grey = Math.round((index / Math.max(1, w * h - 1)) * 255);
              data.set([grey, grey, grey, 255], index * 4);
            }
            return { width: w, height: h, data };
          };
        }
        if (property === "putImageData") {
          return (image: { data: Uint8ClampedArray }) => {
            record.pixels = image.data;
            record.calls.push(["putImageData"]);
          };
        }
        if (property in target) return target[property];
        return log(property);
      },
      set(target, property: string, value: unknown) {
        target[property] = value;
        record.calls.push([`set:${property}`, value]);
        return true;
      },
    });
    return { canvas: canvasRef, ctx: ctx as unknown as BakeSurface["ctx"] };
  };
  return { surfaces, factory };
}

const input = {} as CanvasImageSource;

describe("bake recipes (design-system 5.3.3 T1, 5.3.5)", () => {
  it("validates sizes and inputs", () => {
    expect(() => validateRecipe({ kind: "mosaic", width: 0, height: 10, cell: 4 }, [input])).toThrow(RangeError);
    expect(() => validateRecipe({ kind: "mosaic", width: 10, height: 10, cell: 4 }, [])).toThrow(RangeError);
    expect(() => validateRecipe({ kind: "noise", width: 9_000, height: 10, seed: "a", alpha: 1, mono: true }, [])).toThrow(
      RangeError,
    );
    expect(bakeInputCount({ kind: "rings", width: 4, height: 4, cx: 0.5, cy: 0.5, radii: [1], color: "#fff", lineWidth: 1 })).toBe(0);
  });

  it("bakes all seven Transit shadows with one reusable scratch canvas", () => {
    const { surfaces, factory } = recorder();
    runBake({ kind: "transit-ring", width: 832, height: 832, radius: 300, scale: 1 }, [], factory);
    expect(surfaces).toHaveLength(2);
    const [out, scratch] = surfaces;
    expect(out.calls.filter(([op]) => op === "drawImage")).toEqual(
      Array(7).fill(["drawImage", scratch.canvasRef, 0, 0]),
    );
    expect(scratch.calls.filter(([op]) => op === "clearRect")).toHaveLength(7);
    expect(out.calls.filter(([op]) => op === "stop")).toHaveLength(12);
  });

  it("parses hex colours", () => {
    expect(parseHex("#d4ff00")).toEqual([212, 255, 0]);
    expect(parseHex("#fff")).toEqual([255, 255, 255]);
    expect(parseHex("lime")).toEqual([0, 0, 0]);
  });

  it("blurs by downscale over edge-extended borders, so the copy stays opaque", () => {
    const { surfaces, factory } = recorder();
    const out = runBake({ kind: "blur", width: 800, height: 400, downscale: 8, radius: 3 }, [input], factory);
    expect(out.canvas.width).toBe(800);
    // The output, the reduced copy, the copy padded by three radii and a pixel, the blurred pad.
    expect(surfaces.map((surface) => [surface.width, surface.height])).toEqual([
      [800, 400],
      [100, 50],
      [120, 70],
      [120, 70],
    ]);
    const padded = surfaces[2].calls.filter(([name]) => name === "drawImage");
    expect(padded).toHaveLength(9);
    expect(padded[1]).toEqual(["drawImage", surfaces[1].canvasRef, 0, 0, 1, 50, 0, 10, 10, 50]);
    expect(surfaces[3].state.filter).toBe("blur(3px)");
    const back = surfaces[0].calls.filter(([name]) => name === "drawImage");
    expect(back).toEqual([["drawImage", surfaces[3].canvasRef, 10, 10, 100, 50, 0, 0, 800, 400]]);
  });

  it("keeps a blur at its reduced size when asked", () => {
    const recipe: BakeRecipe = { kind: "blur", width: 800, height: 400, downscale: 8, radius: 3, output: "reduced" };
    expect(bakeSize(recipe)).toEqual({ width: 100, height: 50 });
    const { surfaces, factory } = recorder();
    runBake(recipe, [input], factory);
    expect([surfaces[0].width, surfaces[0].height]).toEqual([100, 50]);
  });

  it("bakes noise deterministically from its seed", () => {
    const bake = (seed: string) => {
      const { surfaces, factory } = recorder();
      runBake({ kind: "noise", width: 8, height: 8, seed, alpha: 0.5, mono: true }, [], factory);
      return Array.from(surfaces[0].pixels ?? []);
    };
    expect(bake("hub")).toEqual(bake("hub"));
    expect(bake("hub")).not.toEqual(bake("other"));
    expect(bake("hub")[3]).toBe(128);
  });

  it("maps luminance onto the duotone's two colours", () => {
    const { surfaces, factory } = recorder();
    runBake({ kind: "duotone", width: 2, height: 1, dark: "#000000", light: "#d4ff00", halftone: 0 }, [input], factory);
    const pixels = Array.from(surfaces[0].pixels ?? []);
    expect(pixels.slice(0, 3)).toEqual([0, 0, 0]);
    expect(pixels.slice(4, 7)).toEqual([212, 255, 0]);
  });

  it("draws halftone dots sized by luminance", () => {
    const { surfaces, factory } = recorder();
    runBake({ kind: "duotone", width: 16, height: 16, dark: "#000", light: "#fff", halftone: 8 }, [input], factory);
    const arcs = surfaces[0].calls.filter(([name]) => name === "arc");
    expect(arcs.length).toBeGreaterThan(0);
    const radii = arcs.map((call) => call[3] as number);
    expect(Math.max(...radii)).toBeGreaterThan(Math.min(...radii));
  });

  it("rasterises sprites cell by cell, skipping transparent cells", () => {
    const recipe: BakeRecipe = { kind: "sprite", cell: 3, palette: [null, "#ff0000", "#00ff00"], rows: ["012", "210"] };
    expect(bakeSize(recipe)).toEqual({ width: 9, height: 6 });
    const { surfaces, factory } = recorder();
    runBake(recipe, [], factory);
    const rects = surfaces[0].calls.filter(([name]) => name === "fillRect");
    expect(rects).toHaveLength(4);
    expect(rects[0]).toEqual(["fillRect", 3, 0, 3, 3]);
  });

  it("accumulates a zoom blur in equal-weight steps", () => {
    const { surfaces, factory } = recorder();
    runBake({ kind: "zoom-blur", width: 100, height: 100, cx: 0.5, cy: 0.5, strength: 0.2, steps: 4 }, [input], factory);
    expect(surfaces[0].calls.filter(([name]) => name === "drawImage")).toHaveLength(4);
    // A running average: each step ends with weight 1/4 and an opaque input stays opaque.
    const alphas = surfaces[0].calls.filter(([name]) => name === "set:globalAlpha").map(([, value]) => value);
    expect(alphas).toEqual([1, 1 / 2, 1 / 3, 1 / 4, 1]);
    let alpha = 0;
    alphas.slice(0, 4).forEach((value) => {
      alpha = (value as number) + alpha * (1 - (value as number));
    });
    expect(alpha).toBe(1);
  });

  it("draws the same clouds for the same seed", () => {
    const draw = (seed: string) => {
      const { surfaces, factory } = recorder();
      runBake({ kind: "clouds", width: 200, height: 100, seed, banks: 2, colors: ["#d9dbe6", "#fff8e2"] }, [], factory);
      return JSON.stringify(surfaces[0].calls);
    };
    expect(draw("sky")).toBe(draw("sky"));
    expect(draw("sky")).not.toBe(draw("dusk"));
  });
});
