import { describe, expect, it } from "vitest";

import { assignBuildings, PIXEL_BUILDINGS, PIXEL_BUILDING_IDS, type PixelBuildingId } from "./art/buildings";
import { createBuildingChoicesStore, parseBuildingChoices, PIXEL_BUILDING_STORAGE_PREFIX,
  PIXEL_AUTOMATIC_STORAGE_PREFIX } from "./buildingChoices";

const space = (spaceId: string) => ({ spaceId });

describe("the bar's automatic buildings", () => {
  it("uses every landmark before repeating, then spreads evenly", () => {
    const spaces = Array.from({ length: 95 }, (_, index) => space(`space-${index}`));
    for (const count of [20, PIXEL_BUILDING_IDS.length, spaces.length]) {
      const buildings = assignBuildings(spaces.slice(0, count), {});
      const ids = [...buildings.values()].map((building) => building.id);
      expect(new Set(ids).size).toBe(Math.min(count, PIXEL_BUILDING_IDS.length));
      const counts = PIXEL_BUILDING_IDS.map((id) => ids.filter((value) => value === id).length);
      expect(Math.max(...counts) - Math.min(...counts)).toBeLessThanOrEqual(1);
    }
    expect(PIXEL_BUILDING_IDS.length).toBeGreaterThanOrEqual(30);
    expect(Object.keys(PIXEL_BUILDINGS)).toEqual(PIXEL_BUILDING_IDS);
  });

  it("reserves choices regardless of dock order and keeps a deterministic initial allocation", () => {
    const spaces = Array.from({ length: 20 }, (_, index) => space(`space-${index}`));
    const chosen = { [spaces[19].spaceId]: "rocket-pad" } as const;
    const assigned = assignBuildings(spaces, chosen);
    expect([...assigned.values()].filter(({ id }) => id === "rocket-pad")).toHaveLength(0);
    expect(new Set([...assigned.values()].map(({ id }) => id)).size).toBe(20);
    expect(assignBuildings([...spaces].reverse(), chosen)).toEqual(assigned);
  });

  it("keeps saved buildings across additions, removals, reordering and account reloads", () => {
    const rows = new Map<string, string>();
    const storage = () => ({
      getItem: (key: string) => rows.get(key) ?? null,
      setItem: (key: string, value: string) => { rows.set(key, value); },
    });
    const store = createBuildingChoicesStore(storage);
    const spaces = Array.from({ length: 20 }, (_, index) => space(`space-${index}`));
    store.getState().activate("acc");
    const original = assignBuildings(spaces, {});
    store.getState().remember("acc", original);
    const reload = createBuildingChoicesStore(storage);
    reload.getState().activate("acc");
    const added = assignBuildings([space("a-new-first"), ...spaces], {}, reload.getState().automatic);
    for (const space of spaces) expect(added.get(space.spaceId)).toEqual(original.get(space.spaceId));
    expect(new Set([...added.values()].map(({ id }) => id)).size).toBe(21);
    const remaining = spaces.slice(1).reverse();
    const removed = assignBuildings(remaining, {}, reload.getState().automatic);
    for (const space of remaining) expect(removed.get(space.spaceId)).toEqual(original.get(space.spaceId));
    reload.getState().activate("other");
    expect(reload.getState().automatic).toEqual({});
    reload.getState().activate("acc");
    expect(assignBuildings(spaces, {}, reload.getState().automatic)).toEqual(original);
  });

  it("lets a manual choice override its saved automatic building and clear back to it", () => {
    const store = createBuildingChoicesStore(() => ({ getItem: () => null, setItem: () => {} }));
    store.getState().activate("acc");
    const spaces = [space("a"), space("b")];
    const original = assignBuildings(spaces, {});
    store.getState().remember("acc", original);
    store.getState().choose("acc", "a", "campsite");
    const extra = space("newcomer");
    const added = assignBuildings([...spaces, extra], store.getState().choices,
      store.getState().automatic);
    store.getState().remember("acc", added);
    expect(store.getState().choices.a).toBe("campsite");
    store.getState().choose("acc", "a", null);
    const cleared = assignBuildings([...spaces, extra], {}, store.getState().automatic);
    for (const item of spaces) expect(cleared.get(item.spaceId)).toEqual(original.get(item.spaceId));
    expect(new Set([...cleared.values()].map(({ id }) => id)).size).toBe(3);
  });


});

describe("automatic reservations", () => {
  it("reserves hidden and departed Spaces when a newcomer arrives, then restores them", () => {
    const original = assignBuildings([space("hidden"), space("visible")], {});
    const saved = Object.fromEntries([...original].map(([id, building]) => [id, building.id]));
    const hidden = assignBuildings([space("visible"), space("newcomer")], {}, saved);
    const all = { ...saved, ...Object.fromEntries([...hidden].map(([id, b]) => [id, b.id])) };
    const restored = assignBuildings([space("hidden"), space("visible"), space("newcomer")], {}, all);
    expect(restored.get("hidden")).toEqual(original.get("hidden"));
    expect(new Set([...restored.values()].map(({ id }) => id)).size).toBe(3);
  });

  it("bounds churn, retains active membership first and reloads its own output exactly", () => {
    const rows = new Map<string, string>();
    const storage = () => ({ getItem: (key: string) => rows.get(key) ?? null,
      setItem: (key: string, value: string) => { rows.set(key, value); } });
    const store = createBuildingChoicesStore(storage);
    store.getState().activate("acc");
    for (let index = 0; index < 1010; index += 1) {
      const active = [space("folder-child"), space(`new-${index}`)];
      store.getState().remember("acc", assignBuildings(active, {}, store.getState().automatic));
    }
    const retained = store.getState().automatic;
    expect(Object.keys(retained)).toHaveLength(1000);
    expect(retained["folder-child"]).toBeDefined();
    expect(retained["new-1009"]).toBeDefined();
    expect(parseBuildingChoices(rows.get(`${PIXEL_AUTOMATIC_STORAGE_PREFIX}acc`)!)).toEqual(retained);
    store.getState().remember("acc", assignBuildings([space("folder-child")], {}, retained));
    expect(store.getState().automatic).toBe(retained);
    store.getState().activate("other");
    store.getState().activate("acc");
    expect(store.getState().automatic).toEqual(retained);
  });

  it("respects the serialized length budget even for escaped ids", () => {
    let serialized = "";
    const store = createBuildingChoicesStore(() => ({ getItem: () => null,
      setItem: (_key, value) => { serialized = value; } }));
    store.getState().activate("acc");
    const spaces = Array.from({ length: 1000 }, (_, index) => space(`${index}${"\u0000".repeat(190)}`));
    store.getState().remember("acc", assignBuildings(spaces, {}));
    expect(serialized.length).toBeLessThanOrEqual(256 * 1024);
    expect(parseBuildingChoices(serialized)).toEqual(store.getState().automatic);
  });
});

describe("stored building choices", () => {
  it("reads only valid entries; anything else falls back to automatic", () => {
    expect(parseBuildingChoices(null)).toEqual({});
    expect(parseBuildingChoices("not json")).toEqual({});
    expect(parseBuildingChoices("[1,2]")).toEqual({});
    expect(parseBuildingChoices(JSON.stringify({ a: "windmill", b: "castle", c: 3, "": "kiln" }))).toEqual({ a: "windmill" });
  });

  it("keeps a choice per account under its own versioned key, and clears it back to automatic", () => {
    const rows = new Map<string, string>();
    const store = createBuildingChoicesStore(() => ({ getItem: (key) => rows.get(key) ?? null, setItem: (key, value) => void rows.set(key, value) }));
    store.getState().activate("acc");
    expect(store.getState().choose("acc", "s1", "skyscraper")).toBe(true);
    expect(JSON.parse(rows.get(`${PIXEL_BUILDING_STORAGE_PREFIX}acc`)!)).toEqual({ s1: "skyscraper" });
    expect(store.getState().choose("other", "s1", "kiln")).toBe(false);
    store.getState().choose("acc", "s1", null);
    expect(store.getState().choices).toEqual({});
  });

  it("does not keep a choice the storage refuses", () => {
    const store = createBuildingChoicesStore(() => ({ getItem: () => null, setItem: () => { throw new Error("quota"); } }));
    store.getState().activate("acc");
    expect(store.getState().choose("acc", "s1", "kiln" as PixelBuildingId)).toBe(false);
    expect(store.getState().choices).toEqual({});
  });
});

