import { describe, expect, it } from "vitest";

import { EMPTY_TYPEAHEAD } from "../../shared/ui/overlay/selectModel";
import { switcherKeyAction, switcherTypeahead, type SwitcherKey } from "./useSwitcherKeyboard";

function key(value: string, modifiers: Partial<SwitcherKey> = {}): SwitcherKey {
  return { key: value, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, ...modifiers };
}

describe("switcher keyboard", () => {
  it("moves with the arrows of either axis, whatever the skin's layout, and wraps", () => {
    expect(switcherKeyAction(key("ArrowRight"), 0, 4)).toEqual({ kind: "move", index: 1 });
    expect(switcherKeyAction(key("ArrowDown"), 0, 4)).toEqual({ kind: "move", index: 1 });
    expect(switcherKeyAction(key("ArrowLeft"), 0, 4)).toEqual({ kind: "move", index: 3 });
    expect(switcherKeyAction(key("ArrowUp"), 1, 4)).toEqual({ kind: "move", index: 0 });
    expect(switcherKeyAction(key("ArrowDown"), 3, 4)).toEqual({ kind: "move", index: 0 });
  });

  it("jumps with Home and End, activates with Enter and Space, opens the menu with Shift+F10", () => {
    expect(switcherKeyAction(key("Home"), 2, 4)).toEqual({ kind: "move", index: 0 });
    expect(switcherKeyAction(key("End"), 0, 4)).toEqual({ kind: "move", index: 3 });
    expect(switcherKeyAction(key("Enter"), 0, 4)).toEqual({ kind: "activate" });
    expect(switcherKeyAction(key(" "), 0, 4)).toEqual({ kind: "activate" });
    expect(switcherKeyAction(key("F10", { shiftKey: true }), 0, 4)).toEqual({ kind: "menu" });
    expect(switcherKeyAction(key("ContextMenu"), 0, 4)).toEqual({ kind: "menu" });
  });

  it("leaves app shortcuts alone", () => {
    expect(switcherKeyAction(key("ArrowDown", { ctrlKey: true, altKey: true }), 0, 4)).toEqual({ kind: "none" });
    expect(switcherKeyAction(key("1", { ctrlKey: true }), 0, 4)).toEqual({ kind: "none" });
    expect(switcherKeyAction(key("ArrowDown"), 0, 0)).toEqual({ kind: "none" });
    expect(switcherKeyAction(key("Tab"), 0, 4)).toEqual({ kind: "none" });
  });

  it("finds items by name, cycling on a repeated letter and growing a prefix", () => {
    const labels = ["Istanbul", "Izmir", "Tokyo Crew", "Osaka"];
    expect(switcherTypeahead(labels, EMPTY_TYPEAHEAD, "t", 1_000, 0, "en").index).toBe(2);
    const first = switcherTypeahead(labels, EMPTY_TYPEAHEAD, "i", 1_000, 0, "en");
    expect(first.index).toBe(1);
    expect(switcherTypeahead(labels, first.typeahead, "i", 1_100, first.index, "en").index).toBe(0);
    expect(switcherTypeahead(labels, first.typeahead, "s", 1_100, first.index, "en").index).toBe(0);
    expect(switcherTypeahead(labels, first.typeahead, "q", 1_100, first.index, "en").index).toBe(-1);
  });
});
