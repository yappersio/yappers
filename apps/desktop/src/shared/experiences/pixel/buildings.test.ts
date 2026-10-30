import { describe, expect, it } from "vitest";

import { assignBuildings, PIXEL_BUILDINGS, PIXEL_BUILDING_IDS, type PixelBuildingId }
  from "./art/buildings";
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

  it("reserves choices independently of dock order", () => {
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
    const added = assignBuildings([space("a-new-first"), ...spaces], {},
      reload.getState().automatic);
    for (const item of spaces) expect(added.get(item.spaceId)).toEqual(original.get(item.spaceId));
    expect(new Set([...added.values()].map(({ id }) => id)).size).toBe(21);
    const remaining = spaces.slice(1).reverse();
    const removed = assignBuildings(remaining, {}, reload.getState().automatic);
    for (const { spaceId } of remaining) {
      expect(removed.get(spaceId)).toEqual(original.get(spaceId));
    }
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
    for (const { spaceId } of spaces) expect(cleared.get(spaceId)).toEqual(original.get(spaceId));
    expect(new Set([...cleared.values()].map(({ id }) => id)).size).toBe(3);
  });
});

describe("automatic reservations", () => {
  it("prefers unused history on a tie and restores a remembered Space", () => {
    const original = assignBuildings([space("hidden"), space("visible")], {});
    const saved = Object.fromEntries([...original].map(([id, building]) => [id, building.id]));
    const hidden = assignBuildings([space("visible"), space("newcomer")], {}, saved);
    const all = { ...saved, ...Object.fromEntries([...hidden].map(([id, b]) => [id, b.id])) };
    const restored = assignBuildings([space("hidden"), space("visible"), space("newcomer")],
      {}, all);
    expect(restored.get("hidden")).toEqual(original.get("hidden"));
    expect(new Set([...restored.values()].map(({ id }) => id)).size).toBe(3);
  });

  it("balances current Spaces before history and preserves returning Spaces", () => {
    const active = [space("stayer")];
    const building = PIXEL_BUILDING_IDS[0];
    const history = Object.fromEntries(PIXEL_BUILDING_IDS.flatMap((id, index) =>
      Array.from({ length: index === 0 ? 1 : 3 }, (_, n) => [`past-${index}-${n}`, id])));
    history.stayer = building;
    const expanded = [...active, ...Array.from({ length: 19 }, (_, i) => space(`new-${i}`))];
    const assigned = assignBuildings(expanded, {}, history);
    expect(assigned.get("stayer")?.id).toBe(building);
    expect(new Set([...assigned.values()].map(({ id }) => id)).size).toBe(20);
    const saved = { ...history, ...Object.fromEntries([...assigned].map(([id, b]) => [id, b.id])) };
    const returning = assignBuildings([...expanded, space("past-0-0")], {}, saved);
    expect(returning.get("past-0-0")?.id).toBe(building);
    for (const { spaceId } of expanded) {
      expect(returning.get(spaceId)).toEqual(assigned.get(spaceId));
    }
  });

  it("uses history as a tie-break between equally unused current buildings", () => {
    const [used, rare, ...others] = PIXEL_BUILDING_IDS;
    const history = Object.fromEntries(others.map((id, i) => [`past-${i}`, id]));
    Object.assign(history, { stayer: used, departed: used });
    const assigned = assignBuildings([space("stayer"), space("new")], {}, history);
    expect(assigned.get("new")?.id).toBe(rare);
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
    const serialized = rows.get(`${PIXEL_AUTOMATIC_STORAGE_PREFIX}acc`)!;
    expect(parseBuildingChoices(serialized)).toEqual(retained);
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
    const spaces = Array.from({ length: 1000 }, (_, index) =>
      space(`${index}${"\u0000".repeat(190)}`));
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
    const serialized = JSON.stringify({ a: "windmill", b: "castle", c: 3, "": "kiln" });
    expect(parseBuildingChoices(serialized)).toEqual({ a: "windmill" });
  });

  it("stores choices per account and clears them back to automatic", () => {
    const rows = new Map<string, string>();
    const store = createBuildingChoicesStore(() => ({
      getItem: (key) => rows.get(key) ?? null,
      setItem: (key, value) => void rows.set(key, value),
    }));
    store.getState().activate("acc");
    expect(store.getState().choose("acc", "s1", "skyscraper")).toBe(true);
    const saved = JSON.parse(rows.get(`${PIXEL_BUILDING_STORAGE_PREFIX}acc`)!);
    expect(saved).toEqual({ s1: "skyscraper" });
    expect(store.getState().choose("other", "s1", "kiln")).toBe(false);
    store.getState().choose("acc", "s1", null);
    expect(store.getState().choices).toEqual({});
  });

  it("does not keep a choice the storage refuses", () => {
    const store = createBuildingChoicesStore(() => ({
      getItem: () => null, setItem: () => { throw new Error("quota"); },
    }));
    store.getState().activate("acc");
    expect(store.getState().choose("acc", "s1", "kiln" as PixelBuildingId)).toBe(false);
    expect(store.getState().choices).toEqual({});
  });
});
