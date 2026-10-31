import { describe, expect, it } from "vitest";

import { APPEARANCE_STORAGE_KEY, DEFAULT_APPEARANCE } from "./appearanceSchema";
import { createAppearanceStore, currentDocument, saveFailureIsNews, type AppearanceState } from "./appearanceStore";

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
  it("retains the colour pair identity on unrelated appearance patches", () => {
    const { store } = setup(), colors = store.getState().committed.terminalColors;
    store.getState().previewPatch({ density: "compact" });
    expect(currentDocument(store.getState()).terminalColors).toBe(colors);
  });
  it("rolls back a Threshold preview, then persists a committed choice across reload", () => {
    const { store, memory } = setup();
    const initial = store.getState().committed;
    const saved = memory.items.get(APPEARANCE_STORAGE_KEY);
    store.getState().previewPatch({ selection: { kind: "fixed", look: "terminal-dark" } });
    expect(currentDocument(store.getState()).selection).toEqual({ kind: "fixed", look: "terminal-dark" });
    store.getState().rollbackPreview();
    expect(currentDocument(store.getState())).toEqual(initial);
    expect(memory.items.get(APPEARANCE_STORAGE_KEY)).toBe(saved);
    store.getState().pick({ selection: { kind: "fixed", look: "terminal-dark" }, schemePreference: "system" });
    const reloaded = createAppearanceStore({ storage: () => memory.storage, now: () => 2_000 });
    expect(reloaded.getState().committed).toEqual(store.getState().committed);
  });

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

  it("commits only a picked look and leaves rendering previews reversible", () => {
    const { store, memory } = setup();
    store.getState().previewPatch({ material: "solid", ambient: "off", density: "compact" });
    store.getState().commitChoice({ selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" });
    expect(store.getState().committed).toMatchObject({
      selection: { kind: "fixed", look: "relay-dark" }, material: "glass", ambient: "on", density: "comfortable",
    });
    expect(store.getState().preview).toMatchObject({
      selection: { kind: "fixed", look: "relay-dark" }, material: "solid", ambient: "off", density: "compact",
    });
    store.getState().rollbackPreview();
    expect(currentDocument(store.getState()).selection).toEqual({ kind: "fixed", look: "relay-dark" });
    const reopened = createAppearanceStore({ storage: () => memory.storage, now: () => 2_000 });
    expect(reopened.getState().committed).toEqual(store.getState().committed);
  });

  it("keeps a Relay labels preview reversible across a picked look", () => {
    const { store } = setup();
    store.getState().previewPatch({ relayLabels: "off" });
    store.getState().commitChoice({
      selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark",
    });
    expect(store.getState().committed.relayLabels).toBe("on");
    expect(store.getState().preview?.relayLabels).toBe("off");
  });

  it("drops a preview containing only the old night selection after a picked look is committed", () => {
    const { store } = setup();
    store.getState().previewPatch({ selection: { kind: "auto", day: "pixel-light", night: "night-dark" } });
    store.getState().commitChoice({ selection: { kind: "fixed", look: "lens-light" }, schemePreference: "light" });
    expect(store.getState().preview).toBeNull();
    expect(store.getState().committed.selection).toEqual({ kind: "fixed", look: "lens-light" });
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

  it("the save-failure toast is due at the first failure and at every later failing commit", () => {
    const { store, memory } = setup();
    const news: boolean[] = [];
    store.subscribe((state, previous) => news.push(saveFailureIsNews(previous, state)));
    memory.failWrites(true);
    store.getState().pick({ selection: { kind: "fixed", look: "pixel-light" }, schemePreference: "light" });
    store.getState().previewPatch({ density: "compact" });
    store.getState().rollbackPreview();
    store.getState().pick({ selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" });
    memory.failWrites(false);
    store.getState().reset();
    // pick fails, preview and rollback write nothing, pick fails again, reset saves.
    expect(news).toEqual([true, false, false, true, false]);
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

  it("a pick in a private window reports no failed write, so no toast is due", () => {
    const store = createAppearanceStore({ storage: () => null, now: () => 0 });
    let previous: AppearanceState = store.getState();
    store.getState().pick({ selection: { kind: "fixed", look: "lens-dark" }, schemePreference: "dark" });
    expect(store.getState().saveFailed).toBe(false);
    expect(saveFailureIsNews(previous, store.getState())).toBe(false);
    previous = store.getState();
    store.getState().reset();
    expect(saveFailureIsNews(previous, store.getState())).toBe(false);
    expect(store.getState().committed.selection).toEqual(DEFAULT_APPEARANCE.selection);
  });
});
