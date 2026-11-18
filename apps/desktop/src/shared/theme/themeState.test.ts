import { describe, expect, it } from "vitest";

import { THEME_STORAGE_KEY, type ThemeFile } from "./themeData";
import {
  clearStoredTheme,
  createThemeState,
  currentTheme,
  readStoredTheme,
  writeStoredTheme,
} from "./themeState";

const SAND: ThemeFile = {
  format: 1,
  name: "Sand",
  author: "Mira",
  base: "sky",
  scheme: "light",
  colours: { "--hub-accent": "#0f6b62" },
};

function memoryStorage(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial));
  const storage: Storage = {
    get length() {
      return items.size;
    },
    key: (index) => [...items.keys()][index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => void items.set(key, value),
    removeItem: (key) => void items.delete(key),
    clear: () => items.clear(),
  };
  return { storage, items };
}

describe("the stored theme", () => {
  it("reads only a shape-valid theme, and drops an unknown key", () => {
    const { storage, items } = memoryStorage();
    expect(readStoredTheme(storage)).toBeNull();
    expect(writeStoredTheme(SAND, storage)).toBe(true);
    expect(readStoredTheme(storage)).toEqual(SAND);
    expect(readStoredTheme()).toBeNull(); // no window in this test
    items.set(THEME_STORAGE_KEY, JSON.stringify({ ...SAND, extra: true }));
    expect(readStoredTheme(storage)).toBeNull();
    items.set(THEME_STORAGE_KEY, "not json");
    expect(readStoredTheme(storage)).toBeNull();
    expect(clearStoredTheme(storage)).toBe(true);
    expect(readStoredTheme(storage)).toBeNull();
  });

  it("ignores an oversized stored file instead of parsing it", () => {
    const { storage, items } = memoryStorage();
    items.set(THEME_STORAGE_KEY, JSON.stringify({ ...SAND, name: "x".repeat(20_000) }));
    expect(readStoredTheme(storage)).toBeNull();
  });

  it("keeps the preview over the installed theme and can be seeded without a singleton", () => {
    const state = createThemeState(SAND);
    expect(currentTheme(state.getState())).toBe(SAND);
    state.setState({ preview: { ...SAND, name: "Sea" } });
    expect(currentTheme(state.getState())?.name).toBe("Sea");
  });
});
