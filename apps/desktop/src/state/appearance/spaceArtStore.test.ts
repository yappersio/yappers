import { describe, expect, it } from "vitest";

import {
  HOME_PLACE_KEY,
  SPACE_ART_MAX_ENTRIES,
  SPACE_ART_STORAGE_KEY,
  createSpaceArtStore,
  defaultSpacePlace,
  parsePlaceRef,
  parseSpaceArt,
  placesEqual,
  DEFAULT_HOME_PLACE,ONBOARDING_PLACE,placeForLook,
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
  it("defaults to catalog images and maps legacy/unknown entries without a startup failure", () => {
    expect(defaultSpacePlace("space-1").kind).toBe("catalog");
    expect(DEFAULT_HOME_PLACE).toEqual({kind:"catalog",id:"city-istanbul"});
    expect(ONBOARDING_PLACE).toEqual({kind:"catalog",id:"city-copenhagen"});
    expect(parsePlaceRef({kind:"artwork",id:"istanbul"})).toEqual(DEFAULT_HOME_PLACE);
    expect(parsePlaceRef({kind:"artwork",id:"tokyo"})).toBeNull();
    expect(parsePlaceRef({kind:"unknown",id:"oops"})).toBeNull();
    expect(parsePlaceRef({kind:"catalog",id:"unknown"})).toBeNull();
    expect(parsePlaceRef({kind:"generated",seed:"s",variant:3})).toEqual({kind:"generated",seed:"s",variant:3});
    expect(parsePlaceRef({kind:"generated",seed:"s",variant:4})).toBeNull();
    expect(parsePlaceRef({kind:"generated",seed:"",variant:0})).toBeNull();
    expect(parsePlaceRef({kind:"catalog",id:"city-istanbul",extra:1})).toBeNull();
  });
  it("falls back for an unsupported look without erasing a valid region choice",()=>{
    const region={kind:"catalog",id:"region-europe"} as const;
    expect(placeForLook(region,"s","sky-light")).toEqual(defaultSpacePlace("s","sky-light"));
    expect(placeForLook(region,"s","horizon-dark")).toBe(region);
  });
  it("compares places by value", () => {
    expect(placesEqual({ kind: "catalog", id: "city-istanbul" }, { kind: "catalog", id: "city-istanbul" })).toBe(true);
    expect(placesEqual(defaultSpacePlace("a"), { kind: "generated", seed: "a", variant: 1 })).toBe(false);
  });
});

describe("the Space art map", () => {
  it("drops invalid entries and anything past 512", () => {
    const entries: Record<string, unknown> = { bad: { kind: "artwork", id: "rome" } };
    for (let index = 0; index < SPACE_ART_MAX_ENTRIES + 10; index += 1) {
      entries[`s${index}`] = { kind: "catalog", id: "city-copenhagen" };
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
    store.getState().set("space-1", { kind: "catalog", id: "city-copenhagen" });
    store.getState().set(HOME_PLACE_KEY, { kind: "generated", seed: "me", variant: 2 });
    expect(JSON.parse(storage.getItem(SPACE_ART_STORAGE_KEY)!)).toEqual({
      "space-1": { kind: "catalog", id: "city-copenhagen" },
      home: { kind: "generated", seed: "me", variant: 2 },
    });
    store.getState().set("space-1", null);
    expect(createSpaceArtStore(() => storage).getState().entries).toEqual({
      home: { kind: "generated", seed: "me", variant: 2 },
    });
  });

  it("keeps working in memory when storage throws", () => {
    const failing = memory();
    failing.setItem = () => {
      throw new Error("QuotaExceededError");
    };
    const store = createSpaceArtStore(() => failing);
    store.getState().set("space-1", { kind: "catalog", id: "city-istanbul" });
    expect(store.getState().entries["space-1"]).toEqual({ kind: "catalog", id: "city-istanbul" });
  });
});
