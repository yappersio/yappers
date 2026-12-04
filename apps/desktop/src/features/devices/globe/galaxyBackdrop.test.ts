import { describe, expect, it } from "vitest";
import { globeDots } from "./galaxyBackdrop";

describe("Threshold fallback globe", () => {
  const radius = 1.15;
  const dots = globeDots(radius, 0.1);
  const points = Array.from({ length: dots.length / 3 }, (_, i) =>
    [dots[i * 3]!, dots[i * 3 + 1]!, dots[i * 3 + 2]!] as const);

  it("puts every dot on the sphere, short of the poles", () => {
    expect(points.length).toBeGreaterThan(300);
    for (const [x, y, z] of points) {
      expect(Math.hypot(x, y, z)).toBeCloseTo(radius, 6);
      expect(Math.abs(Math.asin(y / radius)) * 180 / Math.PI).toBeLessThanOrEqual(66 + 1e-6);
    }
  });

  it("draws the equator and both hemispheres' parallels as evenly spaced dot rings", () => {
    const equator = points.filter(([, y]) => Math.abs(y) < 1e-9);
    // Meridians skip the parallels they cross, so the equator ring is the only zero-height set.
    expect(equator.length).toBe(Math.round((2 * Math.PI * radius) / 0.1));
    const gaps = equator.map(([x, , z], i) => {
      const [nx, , nz] = equator[(i + 1) % equator.length]!;
      return Math.hypot(nx - x, nz - z);
    });
    expect(Math.max(...gaps) - Math.min(...gaps)).toBeLessThan(1e-6);
    const north = points.filter(([, y]) => y > 0).length;
    const south = points.filter(([, y]) => y < 0).length;
    expect(north).toBe(south);
  });

  it("never stacks two dots in one place", () => {
    const keys = new Set(points.map((point) => point.map((value) => value.toFixed(5)).join(",")));
    expect(keys.size).toBe(points.length);
  });
});
