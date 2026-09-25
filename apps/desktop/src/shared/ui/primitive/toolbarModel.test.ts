import { describe, expect, it } from "vitest";

import {
  isAppShortcutChord,
  toolbarInitialFocus,
  toolbarMoveFocus,
  toolbarRovingStop,
  type ToolbarItem,
} from "./toolbarModel";

const ITEMS: ToolbarItem[] = [{ id: "reply" }, { id: "edit" }, { id: "pin" }, { id: "delete" }];
const WITH_DISABLED: ToolbarItem[] = [
  { id: "reply" },
  { id: "edit", disabled: true },
  { id: "pin" },
  { id: "delete", disabled: true },
];

describe("toolbarMoveFocus", () => {
  it("moves to the next/previous item horizontally", () => {
    expect(toolbarMoveFocus(ITEMS, "edit", "ArrowRight")).toBe("pin");
    expect(toolbarMoveFocus(ITEMS, "edit", "ArrowLeft")).toBe("reply");
  });

  it("wraps at both ends", () => {
    expect(toolbarMoveFocus(ITEMS, "delete", "ArrowRight")).toBe("reply");
    expect(toolbarMoveFocus(ITEMS, "reply", "ArrowLeft")).toBe("delete");
  });

  it("uses Up/Down for a vertical toolbar", () => {
    expect(toolbarMoveFocus(ITEMS, "reply", "ArrowDown", "vertical")).toBe("edit");
    expect(toolbarMoveFocus(ITEMS, "reply", "ArrowRight", "vertical")).toBeNull();
  });

  it("Home/End jump to the first/last enabled item", () => {
    expect(toolbarMoveFocus(ITEMS, "pin", "Home")).toBe("reply");
    expect(toolbarMoveFocus(ITEMS, "pin", "End")).toBe("delete");
  });

  it("skips disabled items", () => {
    expect(toolbarMoveFocus(WITH_DISABLED, "reply", "ArrowRight")).toBe("pin");
    expect(toolbarMoveFocus(WITH_DISABLED, "pin", "ArrowRight")).toBe("reply");
  });

  it("returns null for an unhandled key", () => {
    expect(toolbarMoveFocus(ITEMS, "reply", "Escape")).toBeNull();
  });

  it("returns null when every item is disabled", () => {
    const allDisabled: ToolbarItem[] = [{ id: "a", disabled: true }];
    expect(toolbarMoveFocus(allDisabled, "a", "ArrowRight")).toBeNull();
  });
});

describe("toolbarInitialFocus", () => {
  it("is the first enabled item", () => {
    expect(toolbarInitialFocus(ITEMS)).toBe("reply");
  });

  it("skips a disabled leading item", () => {
    expect(toolbarInitialFocus([{ id: "a", disabled: true }, { id: "b" }])).toBe("b");
  });

  it("is null when every item is disabled", () => {
    expect(toolbarInitialFocus([{ id: "a", disabled: true }])).toBeNull();
  });

  it("is null for an empty toolbar", () => {
    expect(toolbarInitialFocus([])).toBeNull();
  });
});

describe("toolbarRovingStop (review Y15)", () => {
  const items = [{ id: "reply" }, { id: "edit" }, { id: "more" }];

  it("keeps the requested stop while it names an enabled item", () => {
    expect(toolbarRovingStop(items, "more")).toBe("more");
  });

  it("falls back to the first enabled item when the requested one is removed or disabled", () => {
    expect(toolbarRovingStop(items, "gone")).toBe("reply");
    expect(toolbarRovingStop([{ id: "reply", disabled: true }, { id: "edit" }], "reply")).toBe("edit");
  });

  it("is null when every item is disabled", () => {
    expect(toolbarRovingStop([{ id: "reply", disabled: true }], "reply")).toBeNull();
  });
});

describe("isAppShortcutChord (review Y10, design-system 8.4)", () => {
  const none = { altKey: false, ctrlKey: false, metaKey: false };

  it("leaves Alt, Ctrl and Meta combinations to the app", () => {
    expect(isAppShortcutChord({ ...none, altKey: true })).toBe(true);
    expect(isAppShortcutChord({ ...none, ctrlKey: true, altKey: true })).toBe(true);
    expect(isAppShortcutChord({ ...none, metaKey: true })).toBe(true);
  });

  it("keeps plain and Shift keys for the control", () => {
    expect(isAppShortcutChord(none)).toBe(false);
  });
});
