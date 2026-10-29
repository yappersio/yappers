import { describe, expect, it } from "vitest";

import { LOOK_IDS } from "../../shared/theme/experiences";
import { catalogSet, lookSet } from "../../shared/ui/art/catalogModel";

import {
  HOME_PLACE_KEY,
  SPACE_ART_MAX_ENTRIES,
  SPACE_ART_STORAGE_KEY,
  createSpaceArtStore,
  defaultSpacePlace,
  lookDefaultPlace,
  onboardingPlace,
  parsePlaceRef,
  parseSpaceArt,
  placeForLook,
  placesEqual,
} from "./spaceArtStore";

function memory(initial: Record<string, string> = {}): Storage {
  const items = new Map(Object.entries(initial));
  return {
    get length() {
      return items.size;
    },
    key: (index) => [...items.keys()][index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => void items.set(key, value),
    removeItem: (key) => void items.delete(key),
    clear: () => items.clear(),
  };
}

describe("place references", () => {
  it("defaults Home to the look's own picture and a Space to an image of the look's set", () => {
    expect(lookDefaultPlace("sky-light")).toEqual({ kind: "catalog", id: "sky-abstract-01" });
    expect(lookDefaultPlace("sky-dark")).toEqual({ kind: "catalog", id: "sky-abstract-03" });
    expect(defaultSpacePlace("space-1", "night-dark").id.startsWith("night-")).toBe(true);
    expect(onboardingPlace("night-dark")).toEqual({ kind: "catalog", id: "night-copenhagen" });
    expect(onboardingPlace("lens-light")).toEqual({ kind: "catalog", id: "lens-abstract-07" });
    expect(onboardingPlace("horizon-dark")).toEqual({ kind: "catalog", id: "horizon-abstract-03" });
  });
  it("spreads automatic Spaces across each look's entire pool while keeping stored choices", () => {
    const chosen = { kind: "catalog", id: "sky-istanbul" } as const;
    const storage = memory({ [SPACE_ART_STORAGE_KEY]: JSON.stringify({ saved: chosen }) });
    const saved = createSpaceArtStore(() => storage).getState().entries.saved;
    for (const look of LOOK_IDS) {
      const pool = catalogSet(lookSet(look));
      const assigned = Array.from({ length: 4096 }, (_, index) =>
        defaultSpacePlace(`space-${index}`, look).id);
      expect(new Set(assigned)).toEqual(new Set(pool.map(({ id }) => id)));
      for (const { id } of pool) {
        const count = assigned.filter((value) => value === id).length;
        expect(count).toBeGreaterThan(4096 / pool.length * .75);
        expect(count).toBeLessThan(4096 / pool.length * 1.25);
      }
      expect(defaultSpacePlace("same-space", look)).toEqual(defaultSpacePlace("same-space", look));
      expect(placeForLook(saved, "saved", look)).toBe(saved);
    }
    expect(defaultSpacePlace("space-1", "sky-light")).toEqual(defaultSpacePlace("space-1", "sky-dark"));
    expect(onboardingPlace("sky-light")).toEqual({ kind: "catalog", id: "sky-abstract-01" });
    expect(onboardingPlace("sky-dark")).toEqual({ kind: "catalog", id: "sky-abstract-03" });
  });
  it("drops a removed generated scene, a retired id and anything malformed, so the default shows", () => {
    expect(parsePlaceRef({ kind: "artwork", id: "istanbul" })).toBeNull();
    expect(parsePlaceRef({ kind: "catalog", id: "unknown" })).toBeNull();
    expect(parsePlaceRef({ kind: "catalog", id: "city-istanbul" })).toBeNull();
    expect(parsePlaceRef({ kind: "generated", seed: "s", variant: 3 })).toBeNull();
    expect(parsePlaceRef({ kind: "catalog", id: "sky-istanbul", extra: 1 })).toBeNull();
    expect(parsePlaceRef({ kind: "catalog", id: "horizon-region-europe" })).toEqual({ kind: "catalog", id: "horizon-region-europe" });
  });
  it("keeps a chosen image in every look and falls back to the look's default without one", () => {
    const region = { kind: "catalog", id: "horizon-region-europe" } as const;
    expect(placeForLook(region, "s", "sky-light")).toBe(region);
    expect(placeForLook(region, "s", "pixel-dark")).toBe(region);
    expect(placeForLook(null, "s", "pixel-dark")).toEqual(defaultSpacePlace("s", "pixel-dark"));
    expect(placeForLook(null, HOME_PLACE_KEY, "relay-dark", true)).toEqual(lookDefaultPlace("relay-dark"));
  });
  it("compares places by value", () => {
    expect(placesEqual({ kind: "catalog", id: "sky-istanbul" }, { kind: "catalog", id: "sky-istanbul" })).toBe(true);
    expect(placesEqual({ kind: "catalog", id: "sky-istanbul" }, { kind: "catalog", id: "night-istanbul" })).toBe(false);
  });
});

describe("the Space art map", () => {
  it("drops invalid entries and anything past 512", () => {
    const entries: Record<string, unknown> = { bad: { kind: "artwork", id: "rome" } };
    for (let index = 0; index < SPACE_ART_MAX_ENTRIES + 10; index += 1) {
      entries[`s${index}`] = { kind: "catalog", id: "sky-copenhagen" };
    }
    const parsed = parseSpaceArt(JSON.stringify(entries));
    expect(Object.keys(parsed)).toHaveLength(SPACE_ART_MAX_ENTRIES);
    expect(parsed.bad).toBeUndefined();
    expect(parseSpaceArt("not json")).toEqual({});
    expect(parseSpaceArt(null)).toEqual({});
  });

  it("stores, clears and persists device-local choices", () => {
    const storage = memory();
    const store = createSpaceArtStore(() => storage);
    store.getState().set("space-1", { kind: "catalog", id: "sky-copenhagen" });
    store.getState().set(HOME_PLACE_KEY, { kind: "catalog", id: "relay-miami" });
    expect(JSON.parse(storage.getItem(SPACE_ART_STORAGE_KEY)!)).toEqual({
      "space-1": { kind: "catalog", id: "sky-copenhagen" },
      home: { kind: "catalog", id: "relay-miami" },
    });
    store.getState().set("space-1", null);
    expect(createSpaceArtStore(() => storage).getState().entries).toEqual({
      home: { kind: "catalog", id: "relay-miami" },
    });
  });

  it("keeps working in memory when storage throws", () => {
    const failing = memory();
    failing.setItem = () => {
      throw new Error("QuotaExceededError");
    };
    const store = createSpaceArtStore(() => failing);
    store.getState().set("space-1", { kind: "catalog", id: "sky-istanbul" });
    expect(store.getState().entries["space-1"]).toEqual({ kind: "catalog", id: "sky-istanbul" });
  });
});
