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
  it("a Space defaults to its generated scene, variant 0", () => {
    expect(defaultSpacePlace("space-1")).toEqual({ kind: "generated", seed: "space-1", variant: 0 });
  });

  it("parses the two artworks and generated variants 0 to 3 only", () => {
    expect(parsePlaceRef({ kind: "artwork", id: "tokyo" })).toEqual({ kind: "artwork", id: "tokyo" });
    expect(parsePlaceRef({ kind: "generated", seed: "s", variant: 3 })).toEqual({
      kind: "generated",
      seed: "s",
      variant: 3,
    });
    expect(parsePlaceRef({ kind: "artwork", id: "paris" })).toBeNull();
    expect(parsePlaceRef({ kind: "generated", seed: "s", variant: 4 })).toBeNull();
    expect(parsePlaceRef({ kind: "generated", seed: "", variant: 0 })).toBeNull();
    expect(parsePlaceRef({ kind: "artwork", id: "tokyo", extra: 1 })).toBeNull();
  });

  it("compares places by value", () => {
    expect(placesEqual({ kind: "artwork", id: "istanbul" }, { kind: "artwork", id: "istanbul" })).toBe(true);
    expect(placesEqual(defaultSpacePlace("a"), { kind: "generated", seed: "a", variant: 1 })).toBe(false);
  });
});

describe("the Space art map", () => {
  it("drops invalid entries and anything past 512", () => {
    const entries: Record<string, unknown> = { bad: { kind: "artwork", id: "rome" } };
    for (let index = 0; index < SPACE_ART_MAX_ENTRIES + 10; index += 1) {
      entries[`s${index}`] = { kind: "artwork", id: "tokyo" };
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
    store.getState().set("space-1", { kind: "artwork", id: "tokyo" });
    store.getState().set(HOME_PLACE_KEY, { kind: "generated", seed: "me", variant: 2 });
    expect(JSON.parse(storage.getItem(SPACE_ART_STORAGE_KEY)!)).toEqual({
      "space-1": { kind: "artwork", id: "tokyo" },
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
    store.getState().set("space-1", { kind: "artwork", id: "istanbul" });
    expect(store.getState().entries["space-1"]).toEqual({ kind: "artwork", id: "istanbul" });
  });
});
