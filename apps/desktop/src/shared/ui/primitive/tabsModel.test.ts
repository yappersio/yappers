import { describe, expect, it } from "vitest";

import { tabsMoveFocus, tabsNeighborAfterClose, type TabItem } from "./tabsModel";

const ITEMS: TabItem[] = [{ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }];
const WITH_DISABLED: TabItem[] = [{ id: "a" }, { id: "b", disabled: true }, { id: "c" }, { id: "d", disabled: true }];

describe("tabsMoveFocus", () => {
  it("moves to the next/previous tab horizontally", () => {
    expect(tabsMoveFocus(ITEMS, "b", "ArrowRight")).toBe("c");
    expect(tabsMoveFocus(ITEMS, "b", "ArrowLeft")).toBe("a");
  });

  it("wraps from the last tab to the first, and from the first to the last", () => {
    expect(tabsMoveFocus(ITEMS, "d", "ArrowRight")).toBe("a");
    expect(tabsMoveFocus(ITEMS, "a", "ArrowLeft")).toBe("d");
  });

  it("uses Up/Down for a vertical tablist and ignores Left/Right", () => {
    expect(tabsMoveFocus(ITEMS, "a", "ArrowDown", "vertical")).toBe("b");
    expect(tabsMoveFocus(ITEMS, "b", "ArrowUp", "vertical")).toBe("a");
    expect(tabsMoveFocus(ITEMS, "a", "ArrowRight", "vertical")).toBeNull();
  });

  it("Home/End jump to the first/last enabled tab", () => {
    expect(tabsMoveFocus(ITEMS, "c", "Home")).toBe("a");
    expect(tabsMoveFocus(ITEMS, "b", "End")).toBe("d");
  });

  it("skips disabled tabs when moving", () => {
    expect(tabsMoveFocus(WITH_DISABLED, "a", "ArrowRight")).toBe("c");
    expect(tabsMoveFocus(WITH_DISABLED, "c", "ArrowRight")).toBe("a"); // wraps past the disabled "d"
    expect(tabsMoveFocus(WITH_DISABLED, "a", "ArrowLeft")).toBe("c"); // wraps past the disabled "d"
  });

  it("skips disabled tabs for Home/End too", () => {
    expect(tabsMoveFocus(WITH_DISABLED, "c", "Home")).toBe("a");
    expect(tabsMoveFocus(WITH_DISABLED, "a", "End")).toBe("c");
  });

  it("returns null for a key it does not handle", () => {
    expect(tabsMoveFocus(ITEMS, "a", "Tab")).toBeNull();
    expect(tabsMoveFocus(ITEMS, "a", "Escape")).toBeNull();
  });

  it("returns null when every tab is disabled", () => {
    const allDisabled: TabItem[] = [{ id: "a", disabled: true }, { id: "b", disabled: true }];
    expect(tabsMoveFocus(allDisabled, "a", "ArrowRight")).toBeNull();
    expect(tabsMoveFocus(allDisabled, "a", "Home")).toBeNull();
  });

  it("still resolves from an id that is not in the list (e.g. focus starting cold)", () => {
    expect(tabsMoveFocus(ITEMS, "unknown", "ArrowRight")).toBe("a");
    expect(tabsMoveFocus(ITEMS, "unknown", "ArrowLeft")).toBe("d");
  });
});

describe("tabsNeighborAfterClose", () => {
  it("moves focus to the next tab when one exists", () => {
    expect(tabsNeighborAfterClose(ITEMS, "b")).toBe("c");
  });

  it("falls back to the previous tab when the closed tab was last", () => {
    expect(tabsNeighborAfterClose(ITEMS, "d")).toBe("c");
  });

  it("skips disabled neighbors in both directions", () => {
    expect(tabsNeighborAfterClose(WITH_DISABLED, "a")).toBe("c"); // "b" is disabled
    expect(tabsNeighborAfterClose(WITH_DISABLED, "c")).toBe("a"); // "d" is disabled, falls back
  });

  it("returns null for a single remaining (or closed-and-gone) tab", () => {
    expect(tabsNeighborAfterClose([{ id: "only" }], "only")).toBeNull();
  });

  it("returns null for an id that is not in the list", () => {
    expect(tabsNeighborAfterClose(ITEMS, "unknown")).toBeNull();
  });
});
