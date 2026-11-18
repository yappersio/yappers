import { describe, expect, it } from "vitest";

import { createThemeActions } from "../../state/appearance/themeStore";
import type { LookId } from "./experiences";
import { createThemeState, currentTheme } from "./themeState";
import { writeThemeOverrides } from "./themePaints";
import { THEME_STORAGE_KEY, type ThemeFile } from "./themeData";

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

function fakeStyle() {
  const props = new Map<string, string>();
  const removals: string[] = [];
  return {
    props,
    removals,
    style: {
      setProperty: (name: string, value: string) => void props.set(name, value),
      removeProperty: (name: string) => {
        removals.push(name);
        props.delete(name);
        return "";
      },
    },
  };
}

const SAND: ThemeFile = {
  format: 1,
  name: "Sand",
  author: "Mira",
  base: "sky",
  scheme: "light",
  colours: { "--hub-accent": "#0f6b62", "--hub-bg-window": "#efe6d5" },
};

const EMBER: ThemeFile = {
  format: 1,
  name: "Ember",
  author: "Kai",
  base: "terminal",
  scheme: "dark",
  colours: { "--hub-bg-window": "#0b1020", "--hub-text-primary": "#ffcc66" },
  structure: { radius: "square", type: "mono" },
};

function harness(initialLook: LookId = "sky-light") {
  const state = createThemeState(null);
  const memory = memoryStorage();
  const paint = fakeStyle();
  let look = initialLook;
  let committedLook = initialLook;
  const selections: LookId[] = [];
  const actions = createThemeActions({
    state,
    storage: () => memory.storage,
    apply: () => writeThemeOverrides(paint.style, currentTheme(state.getState()), look),
    previewSelection: (choice) => {
      if (choice.selection.kind === "fixed") {
        look = choice.selection.look;
        selections.push(choice.selection.look);
      }
    },
    rollbackSelection: () => {
      look = committedLook;
    },
    currentLook: () => look,
  });
  return {
    state,
    memory,
    paint,
    actions,
    selections,
    setLook(next: LookId) {
      look = next;
      committedLook = next;
    },
  };
}

describe("writing a theme onto a look", () => {
  it("sets only the theme's tokens and ignores a theme for another look", () => {
    const paint = fakeStyle();
    writeThemeOverrides(paint.style, SAND, "sky-light");
    expect(paint.props.get("--hub-accent")).toBe("#0f6b62");
    expect(paint.props.get("--hub-bg-window")).toBe("#efe6d5");
    expect(paint.props.has("--hub-text-primary")).toBe(false);
    writeThemeOverrides(paint.style, SAND, "sky-dark");
    expect(paint.props.size).toBe(0);
  });

  it("clears every contract token before writing, so a look switch cannot keep stale values", () => {
    const paint = fakeStyle();
    writeThemeOverrides(paint.style, SAND, "sky-light");
    const before = paint.removals.length;
    writeThemeOverrides(paint.style, null, "sky-light");
    expect(paint.removals.length).toBeGreaterThan(before);
    expect(paint.removals).toContain("--hub-accent");
    expect(paint.props.size).toBe(0);
  });

  it("applies the closed structure choices and never writes color-scheme", () => {
    const paint = fakeStyle();
    writeThemeOverrides(paint.style, {
      ...EMBER,
      colours: { ...EMBER.colours, "color-scheme": "dark" },
    }, "terminal-dark");
    expect(paint.props.get("--hub-radius-control")).toBe("0px");
    expect(paint.props.get("--hub-font-display")).toBe('"Fira Code", "Cascadia Mono", Consolas, monospace');
    expect(paint.props.has("color-scheme")).toBe(false);
    expect(paint.props.get("--hub-text-primary")).toBe("#ffcc66");
  });
});

describe("preview, keep and cancel", () => {
  it("previews on the same look, then cancel clears every inline value", () => {
    const test = harness();
    test.actions.preview(SAND);
    expect(test.state.getState().preview).toBe(SAND);
    expect(test.paint.props.get("--hub-accent")).toBe("#0f6b62");
    expect(test.memory.items.has(THEME_STORAGE_KEY)).toBe(false);

    test.actions.rollbackPreview();
    expect(test.state.getState().preview).toBeNull();
    expect(test.paint.props.size).toBe(0);
    expect(test.memory.items.has(THEME_STORAGE_KEY)).toBe(false);
  });

  it("keeps a preview in storage, and the same values reappear after a reload", () => {
    const test = harness();
    test.actions.preview(SAND);
    expect(test.actions.commitPreview()).toBe(true);
    expect(test.state.getState().installed).toBe(SAND);
    expect(test.state.getState().preview).toBeNull();
    expect(test.paint.props.get("--hub-accent")).toBe("#0f6b62");
    const stored = JSON.parse(test.memory.items.get(THEME_STORAGE_KEY)!) as ThemeFile;
    expect(stored).toEqual(SAND);

    const reloaded = createThemeState(stored);
    const paint = fakeStyle();
    writeThemeOverrides(paint.style, currentTheme(reloaded.getState()), "sky-light");
    expect(paint.props.get("--hub-accent")).toBe("#0f6b62");
  });

  it("asks for the theme's look when it differs, and cancel restores the committed one", () => {
    const test = harness();
    test.actions.preview(EMBER);
    expect(test.selections).toEqual(["terminal-dark"]);
    expect(test.paint.props.size).toBe(0); // the switch has not applied yet
    writeThemeOverrides(test.paint.style, currentTheme(test.state.getState()), "terminal-dark");
    expect(test.paint.props.get("--hub-text-primary")).toBe("#ffcc66");

    test.actions.rollbackPreview();
    expect(test.state.getState().preview).toBeNull();
    expect(test.selections).toEqual(["terminal-dark"]);
    expect(test.paint.props.size).toBe(0);
  });

  it("removes an installed theme and its storage without changing the look", () => {
    const test = harness();
    test.actions.preview(SAND);
    test.actions.commitPreview();
    expect(test.memory.items.has(THEME_STORAGE_KEY)).toBe(true);
    expect(test.actions.remove()).toBe(true);
    expect(test.state.getState().installed).toBeNull();
    expect(test.paint.props.size).toBe(0);
    expect(test.memory.items.has(THEME_STORAGE_KEY)).toBe(false);
  });

  it("clears the old theme when the user switches to another look", () => {
    const test = harness();
    test.actions.preview(SAND);
    test.actions.commitPreview();
    test.setLook("sky-dark");
    writeThemeOverrides(test.paint.style, currentTheme(test.state.getState()), "sky-dark");
    expect(test.paint.props.size).toBe(0);
  });

  it("reports a refused storage write but keeps the theme in memory", () => {
    const test = harness();
    const original = test.memory.storage.setItem;
    test.memory.storage.setItem = () => {
      throw new Error("quota");
    };
    test.actions.preview(SAND);
    expect(test.actions.commitPreview()).toBe(false);
    expect(test.state.getState().installed).toBe(SAND);
    expect(test.state.getState().saveFailed).toBe(true);
    test.memory.storage.setItem = original;
  });
});
