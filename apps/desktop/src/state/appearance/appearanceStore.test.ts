import { describe, expect, it } from "vitest";

import { APPEARANCE_STORAGE_KEY, DEFAULT_APPEARANCE } from "./appearanceSchema";
import { createAppearanceStore, currentDocument } from "./appearanceStore";

function memoryStorage(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial));
  let failWrites = false;
  const storage: Storage = {
    get length() {
      return items.size;
    },
    key: (index) => [...items.keys()][index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => {
      if (failWrites) throw new Error("QuotaExceededError");
      items.set(key, value);
    },
    removeItem: (key) => void items.delete(key),
    clear: () => items.clear(),
  };
  return {
    storage,
    items,
    failWrites(value: boolean) {
      failWrites = value;
    },
  };
}

function setup(initial: Record<string, string> = {}) {
  const memory = memoryStorage(initial);
  let now = 1_000;
  const store = createAppearanceStore({ storage: () => memory.storage, now: () => now });
  return { store, memory, tick: (ms: number) => (now += ms) };
}

describe("appearanceStore", () => {
  it("reads the document synchronously, with no hydration state", () => {
    const stored = { ...DEFAULT_APPEARANCE, density: "compact" };
    const { store } = setup({ [APPEARANCE_STORAGE_KEY]: JSON.stringify(stored) });
    expect(store.getState().committed).toEqual(stored);
    expect(store.getState().firstRun).toBe(false);
    expect(setup().store.getState().firstRun).toBe(true);
  });

  it("previews without writing, commits with a write, rolls back without one", () => {
    const { store, memory } = setup();
    const written = memory.items.get(APPEARANCE_STORAGE_KEY);
    store.getState().previewPatch({ density: "compact" });
    expect(currentDocument(store.getState()).density).toBe("compact");
    expect(memory.items.get(APPEARANCE_STORAGE_KEY)).toBe(written);
    store.getState().rollbackPreview();
    expect(store.getState().preview).toBeNull();
    store.getState().previewPatch({ portals: "quick" });
    store.getState().commitPreview();
    expect(store.getState().committed.portals).toBe("quick");
    expect(JSON.parse(memory.items.get(APPEARANCE_STORAGE_KEY)!).portals).toBe("quick");
  });

  it("pick commits the selection, the scheme preference and pickedAt, with the pending preview", () => {
    const { store, tick } = setup();
    store.getState().previewPatch({ ambient: "low" });
    tick(500);
    store.getState().pick({ selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" });
    const committed = store.getState().committed;
    expect(committed.selection).toEqual({ kind: "fixed", look: "relay-dark" });
    expect(committed.schemePreference).toBe("dark");
    expect(committed.ambient).toBe("low");
    expect(committed.pickedAt).toBe(1_500);
    expect(store.getState().preview).toBeNull();
  });

  it("the safety check tunes material and ambient without pickedAt; a user choice clears its flag", () => {
    const { store } = setup();
    store.getState().autoTune({ material: "tinted", ambient: "low" });
    expect(store.getState().committed).toMatchObject({
      material: "tinted",
      ambient: "low",
      autoTuned: { material: true, ambient: true },
      pickedAt: null,
    });
    store.getState().previewPatch({ material: "glass" });
    expect(currentDocument(store.getState()).autoTuned).toEqual({ material: false, ambient: true });
    store.getState().previewPatch({ ambient: "on" });
    expect(currentDocument(store.getState()).autoTuned).toEqual({ material: false, ambient: false });
  });

  it("reset restores the defaults and keeps the last pick time", () => {
    const { store } = setup();
    store.getState().pick({ selection: { kind: "fixed", look: "lens-dark" }, schemePreference: "dark" });
    store.getState().reset();
    expect(store.getState().committed).toEqual({ ...DEFAULT_APPEARANCE, pickedAt: 1_000 });
  });

  it("a failed write keeps the document in memory and reports it", () => {
    const { store, memory } = setup();
    memory.failWrites(true);
    store.getState().pick({ selection: { kind: "fixed", look: "pixel-light" }, schemePreference: "light" });
    expect(store.getState().committed.selection).toEqual({ kind: "fixed", look: "pixel-light" });
    expect(store.getState().saveFailed).toBe(true);
    memory.failWrites(false);
    store.getState().reset();
    expect(store.getState().saveFailed).toBe(false);
  });
});

describe("appearanceStore without storage", () => {
  it("the safety check in a private window reports no failed write (it reruns every launch)", () => {
    const store = createAppearanceStore({ storage: () => null, now: () => 0 });
    expect(store.getState().firstRun).toBe(true);
    store.getState().autoTune({ material: "tinted", ambient: "low" });
    expect(store.getState().saveFailed).toBe(false);
    expect(store.getState().committed.material).toBe("tinted");
  });
});
