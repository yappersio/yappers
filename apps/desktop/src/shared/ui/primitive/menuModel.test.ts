import { describe, expect, it } from "vitest";

import { EMPTY_TYPEAHEAD } from "../overlay/selectModel";
import {
  ariaKeyShortcuts,
  createMenuExclusivity,
  rootMenuOwnsPress,
  edgeMenuIndex,
  menuHasIcons,
  menuKey,
  menuNavItems,
  wrapMenuIndex,
  type HubMenuEntry,
} from "./menuModel";

const collator = new Intl.Collator("tr", { sensitivity: "base" });
const key = (value: string) => ({ key: value, altKey: false, ctrlKey: false, metaKey: false });
const context = (overrides: Partial<Parameters<typeof menuKey>[3]> = {}) => ({
  submenu: false,
  onSubmenuTrigger: false,
  typeahead: EMPTY_TYPEAHEAD,
  now: 1_000,
  collator,
  ...overrides,
});

const entries: HubMenuEntry[] = [
  { id: "open", label: "Open", onSelect: () => undefined },
  { id: "pin", kind: "checkbox", label: "Pin", checked: true, onCheckedChange: () => undefined },
  { id: "sep", kind: "separator" },
  {
    id: "view",
    kind: "radio-group",
    label: "View",
    value: "list",
    items: [
      { value: "list", label: "List" },
      { value: "grid", label: "Grid", disabled: true },
    ],
    onValueChange: () => undefined,
  },
  {
    id: "more",
    kind: "group",
    label: "More",
    items: [{ id: "move", kind: "submenu", label: "Move to", items: [] }],
  },
  { id: "delete", label: "\u0130ptal et", tone: "danger", disabled: true, onSelect: () => undefined },
];

describe("menu rows", () => {
  it("flattens groups and radio groups in DOM order and keeps disabled rows", () => {
    expect(menuNavItems(entries).map((row) => row.key)).toEqual([
      "open",
      "pin",
      "view:list",
      "view:grid",
      "move",
      "delete",
    ]);
    expect(menuNavItems(entries).filter((row) => row.disabled).map((row) => row.key)).toEqual([
      "view:grid",
      "delete",
    ]);
  });

  it("reserves the icon slot when any row of the level has an icon", () => {
    expect(menuHasIcons(entries)).toBe(false);
    expect(menuHasIcons([...entries, { id: "x", label: "X", icon: "i", onSelect: () => undefined }])).toBe(true);
  });
});

describe("aria-keyshortcuts", () => {
  it("uses the UI Events names of the modifiers, whatever the display names", () => {
    expect(ariaKeyShortcuts(["Ctrl", "Shift", "M"])).toBe("Control+Shift+M");
    expect(ariaKeyShortcuts(["Strg", "C"])).toBe("Control+C");
    expect(ariaKeyShortcuts(["Alt", "F4"])).toBe("Alt+F4");
    expect(ariaKeyShortcuts([])).toBeUndefined();
    expect(ariaKeyShortcuts(undefined)).toBeUndefined();
  });
});

describe("a slider row", () => {
  const volume: HubMenuEntry = {
    kind: "slider",
    id: "volume",
    label: "Volume",
    value: 100,
    min: 0,
    max: 200,
    onValueChange: () => undefined,
  };

  it("is one row among the others, in DOM order, disabled or not", () => {
    const items: HubMenuEntry[] = [
      volume,
      { id: "mute", label: "Mute for me", onSelect: () => undefined },
      { ...volume, id: "second", disabled: true },
    ];
    expect(menuNavItems(items)).toEqual([
      { key: "volume", label: "Volume", disabled: false },
      { key: "mute", label: "Mute for me", disabled: false },
      { key: "second", label: "Volume", disabled: true },
    ]);
  });

  it("moves focus with Up and Down like any row", () => {
    const rows = menuNavItems([volume, { id: "mute", label: "Mute for me", onSelect: () => undefined }]);
    expect(menuKey(rows, key("ArrowDown"), 0, context()).action).toEqual({ type: "focus", index: 1 });
    expect(menuKey(rows, key("ArrowUp"), 0, context()).action).toEqual({ type: "focus", index: 1 });
    // The slider moves its value with Left and Right, which the menu leaves alone.
    expect(menuKey(rows, key("ArrowRight"), 0, context()).action).toEqual({ type: "none" });
    expect(menuKey(rows, key("ArrowLeft"), 0, context()).action).toEqual({ type: "none" });
  });

  it("reserves an icon slot only when it has an icon", () => {
    expect(menuHasIcons([volume])).toBe(false);
    expect(menuHasIcons([{ ...volume, icon: "v" }])).toBe(true);
  });
});

describe("menu keyboard", () => {
  const rows = menuNavItems(entries);

  it("wraps Up and Down and reaches disabled rows", () => {
    expect(wrapMenuIndex(3, 2, 1)).toBe(0);
    expect(wrapMenuIndex(3, 0, -1)).toBe(2);
    expect(wrapMenuIndex(3, -1, 1)).toBe(0);
    expect(wrapMenuIndex(3, -1, -1)).toBe(2);
    expect(wrapMenuIndex(0, 0, 1)).toBe(-1);
    expect(menuKey(rows, key("ArrowDown"), 2, context()).action).toEqual({ type: "focus", index: 3 });
  });

  it("finds the edges", () => {
    expect(edgeMenuIndex(4, "first")).toBe(0);
    expect(edgeMenuIndex(4, "last")).toBe(3);
    expect(edgeMenuIndex(0, "last")).toBe(-1);
    expect(menuKey(rows, key("End"), 0, context()).action).toEqual({ type: "focus", index: 5 });
  });

  it("opens submenus with Right only on a submenu trigger and closes them with Left", () => {
    expect(menuKey(rows, key("ArrowRight"), 4, context({ onSubmenuTrigger: true })).action).toEqual({
      type: "open-submenu",
    });
    expect(menuKey(rows, key("ArrowRight"), 0, context()).action).toEqual({ type: "none" });
    expect(menuKey(rows, key("ArrowLeft"), 0, context({ submenu: true })).action).toEqual({ type: "close-submenu" });
    expect(menuKey(rows, key("ArrowLeft"), 0, context()).action).toEqual({ type: "none" });
  });

  it("closes the tree on Tab", () => {
    expect(menuKey(rows, key("Tab"), 0, context()).action).toEqual({ type: "close-all" });
  });

  it("types ahead diacritic-insensitively, into disabled rows too", () => {
    const result = menuKey(rows, key("i"), 0, context());
    expect(result.action).toEqual({ type: "focus", index: 5 });
    expect(result.typeahead.buffer).toBe("i");
    expect(menuKey(rows, { ...key("p"), ctrlKey: true }, 0, context()).action).toEqual({ type: "none" });
  });
});

describe("one root menu at a time (owner 2026-10-03)", () => {
  it("closes the menu that was open when another opens, and only once", () => {
    const menus = createMenuExclusivity();
    const closed: string[] = [];
    const releaseRow = menus.claim(() => closed.push("row"));
    menus.claim(() => closed.push("more"));
    expect(closed).toEqual(["row"]);
    // The closed menu letting go later releases nothing of the newer one.
    releaseRow();
    menus.claim(() => closed.push("other"));
    expect(closed).toEqual(["row", "more"]);
  });

  it("counts a press on the opener as inside a menu button, never inside a context menu", () => {
    const row = { contains: (node: unknown) => node === row || node === child } as unknown as Node;
    const child = {} as Node;
    expect(rootMenuOwnsPress("menu", row as HTMLElement, child)).toBe(true);
    expect(rootMenuOwnsPress("context-menu", row as HTMLElement, child)).toBe(false);
    expect(rootMenuOwnsPress("context-menu", row as HTMLElement, row)).toBe(false);
    expect(rootMenuOwnsPress("menu", null, child)).toBe(false);
  });
});
