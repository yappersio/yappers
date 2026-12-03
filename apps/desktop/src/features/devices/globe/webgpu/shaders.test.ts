import { describe, expect, it } from "vitest";
import nebulaWgsl from "./nebula.wgsl?raw";
import postWgsl from "./post.wgsl?raw";
import starsWgsl from "./stars.wgsl?raw";
import trailsWgsl from "./trails.wgsl?raw";

/** The body of one WGSL function, up to its closing brace at column 0. */
function fn(source: string, name: string): string {
  const start = source.indexOf(`fn ${name}(`);
  expect(start).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf("\n}", start));
}

describe("device map shaders", () => {
  it("hashes negative cells apart instead of clamping them to zero", () => {
    // f32 -> u32 of a negative value is 0: every cell left of or above the centre hashed alike,
    // which drew Pixel's stars as bars and cut Aperture's bokeh into rectangles.
    const hash = fn(nebulaWgsl, "hash21");
    expect(hash).toContain("bitcast<u32>(i32(p.x))");
    expect(hash).toContain("bitcast<u32>(i32(p.y))");
    expect(hash).not.toMatch(/\bu32\(p\./u);
  });

  it("sums Aperture's neighbouring bokeh cells so no disc ends at a cell edge", () => {
    const lens = nebulaWgsl.slice(nebulaWgsl.indexOf("} else if (mode == 4u) {"), nebulaWgsl.indexOf("} else if (mode == 5u) {"));
    expect(lens).toContain("for (var dy = -1; dy <= 1; dy++)");
    expect(lens).toContain("for (var dx = -1; dx <= 1; dx++)");
  });

  it("draws Threshold as a crisp 1-bit dotted globe, with no glyph rain or ordered dither", () => {
    expect(nebulaWgsl).toContain("fn globe(frag: vec2f) -> f32");
    expect(nebulaWgsl).not.toMatch(/glyph/u);
    expect(postWgsl).not.toMatch(/bayer/u);
    expect(postWgsl).toContain("let bit = step(0.5, luma(color) * 1.45);");
    // Read texel for texel: no zoom or parallax resample of the dot grid.
    expect(postWgsl).toMatch(/if \(mode == 2u\) \{[^}]*lookup = uv;/u);
    // No sub-pixel stripe masks on Threshold's dust or lights.
    expect(starsWgsl).not.toContain("fract(local.x * 3.0 + local.y * 2.0)");
    expect(trailsWgsl).not.toContain("fract(local.x * 3.0 + local.y * 2.0)");
  });

  it("keeps the globe radius in step between the backdrop and the trail occlusion", () => {
    const backdrop = /const GLOBE_RADIUS = ([\d.]+);/u.exec(nebulaWgsl)?.[1];
    const trails = /const GLOBE_RADIUS_PX = ([\d.]+);/u.exec(trailsWgsl)?.[1];
    expect(backdrop).toBeDefined();
    expect(trails).toBe(backdrop);
  });
});
