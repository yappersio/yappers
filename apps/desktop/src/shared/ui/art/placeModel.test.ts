import { describe, expect, it } from "vitest";

import { CATALOG_IDS } from "./catalogModel";
import {
  ARCHETYPE_LANDMARKS,
  ARCHETYPE_WEIGHTS,
  LANDMARK_KINDS,
  placeArchetype,
  placeCoordinates,
  placeKey,
  placeLandmark,
} from "./placeModel";

describe("place identity (design-system 11.4)", () => {
  it("keys a place by its catalog id and the asset revision", () => {
    expect(placeKey({ kind: "catalog", id: "sky-istanbul" })).toMatch(/^catalog:sky-istanbul@[0-9a-f]+$/u);
  });

  it("draws a stable landmark from the place's archetype pool, and every archetype is reachable", () => {
    const archetypes = new Set<string>();
    for (const id of CATALOG_IDS) {
      const place = { kind: "catalog", id } as const;
      expect(placeLandmark(place)).toBe(placeLandmark({ ...place }));
      expect(ARCHETYPE_LANDMARKS[placeArchetype(place)]).toContain(placeLandmark(place));
      expect(LANDMARK_KINDS).toContain(placeLandmark(place));
      archetypes.add(placeArchetype(place));
    }
    expect(archetypes.size).toBeGreaterThan(Object.keys(ARCHETYPE_WEIGHTS).length / 2);
  });

  it("knows Istanbul's coordinates in every set and no other place's", () => {
    for (const id of ["sky-istanbul", "night-istanbul", "pixel-istanbul", "relay-istanbul"] as const) {
      expect(placeCoordinates({ kind: "catalog", id })).toEqual({ latitude: 41.0086, longitude: 28.9802 });
    }
    expect(placeCoordinates({ kind: "catalog", id: "sky-abstract-01" })).toBeNull();
  });
});
