import { describe, expect, it } from "vitest";

import { CATALOG_REVISION } from "./catalogModel";
import { ARCHETYPE_LANDMARKS } from "./landmarks";
import { ARCHETYPE_WEIGHTS, derivePlace, placeKey, variantArchetype } from "./placeModel";

const seeds = Array.from({ length: 200 }, (_, index) => `space-${index}`);

describe("the place model (design-system 11.4)", () => {
  it("is deterministic", () => {
    const ref = { kind: "generated", seed: "space-7", variant: 2 } as const;
    expect(derivePlace(ref)).toEqual(derivePlace({ ...ref }));
  });

  it("keys places by kind, seed and variant", () => {
    expect(placeKey({ kind: "generated", seed: "a", variant: 1 })).toBe("gen:a:1");
    expect(placeKey({ kind: "catalog", id: "city-copenhagen" })).toBe(`catalog:city-copenhagen@${CATALOG_REVISION}`);
  });

  it("keeps every field in its range", () => {
    for (const seed of seeds) {
      const model = derivePlace({ kind: "generated", seed, variant: 0 });
      expect(model.landmark.x).toBeGreaterThanOrEqual(0.28);
      expect(model.landmark.x).toBeLessThanOrEqual(0.72);
      expect(model.landmark.height).toBeGreaterThanOrEqual(0.34);
      expect(model.landmark.height).toBeLessThanOrEqual(0.58);
      expect(model.horizonY).toBeGreaterThanOrEqual(0.55);
      expect(model.horizonY).toBeLessThanOrEqual(0.68);
      expect(ARCHETYPE_LANDMARKS[model.archetype]).toContain(model.landmark.kind);
      expect(model.accentHue).toBeGreaterThanOrEqual(0);
      expect(model.accentHue).toBeLessThan(360);
      expect(model.layers.map((layer) => layer.depth)).toEqual(["far", "mid", "near"]);
      for (const layer of model.layers) {
        expect(layer.buildings.length).toBeGreaterThanOrEqual(18);
        expect(layer.buildings.length).toBeLessThanOrEqual(60);
        expect(layer.windowDensity).toBeGreaterThanOrEqual(0.1);
        expect(layer.windowDensity).toBeLessThanOrEqual(0.35);
      }
      if (["harbor", "fjord", "lakeside"].includes(model.archetype)) expect(model.water).not.toBeNull();
      if (["fjord", "hillside", "desert", "plateau"].includes(model.archetype)) {
        expect(model.relief?.length).toBeGreaterThanOrEqual(2);
      } else {
        expect(model.relief).toBeNull();
      }
      if (model.archetype !== "harbor") expect(model.details.boats).toBe(0);
    }
  });

  it("gives the four variants of one Space four different archetypes", () => {
    for (const seed of seeds) {
      const archetypes = ([0, 1, 2, 3] as const).map((variant) => variantArchetype(seed, variant));
      expect(new Set(archetypes).size).toBe(4);
      expect(derivePlace({ kind: "generated", seed, variant: 1 }).archetype).toBe(archetypes[1]);
    }
  });

  it("draws archetypes roughly by their weights", () => {
    const counts: Record<string, number> = {};
    for (let index = 0; index < 4_000; index += 1) {
      const archetype = derivePlace({ kind: "generated", seed: `w-${index}`, variant: 0 }).archetype;
      counts[archetype] = (counts[archetype] ?? 0) + 1;
    }
    const total = Object.values(ARCHETYPE_WEIGHTS).reduce((sum, weight) => sum + weight, 0);
    for (const [archetype, weight] of Object.entries(ARCHETYPE_WEIGHTS)) {
      expect(Math.abs((counts[archetype] ?? 0) / 4_000 - weight / total)).toBeLessThan(0.03);
    }
  });

  it("uses catalog identity and retains only coordinates already known for Istanbul",()=>{
    const city=derivePlace({kind:"catalog",id:"city-istanbul"});
    expect(city.catalog).toEqual({id:"city-istanbul",coordinates:{latitude:41.0086,longitude:28.9802}});
    expect(derivePlace({kind:"catalog",id:"abstract-01"}).catalog).toEqual({id:"abstract-01",coordinates:null});
    expect(placeKey({kind:"catalog",id:"city-istanbul"})).toContain("catalog:city-istanbul@");
  });
});
