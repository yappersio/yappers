import { describe, expect, it, vi } from "vitest";

import {
  createLayerStack,
  layerSound,
  type LayerEntryOptions,
  type LayerKind,
  type LayerStackHost,
} from "./layerStack";

vi.mock("../../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

function setup() {
  const announce = vi.fn<NonNullable<LayerStackHost["announce"]>>();
  const host: LayerStackHost = {
    listen: () => () => undefined,
    applyInert: () => undefined,
    activeElement: () => null,
    tabbables: () => [],
    containerOf: (element) => element,
    announce,
  };
  const stack = createLayerStack(host);
  const options = (overrides: Partial<LayerEntryOptions> = {}): LayerEntryOptions => ({
    kind: "menu",
    element: () => null,
    onDismiss: () => undefined,
    ...overrides,
  });
  return { stack, announce, options };
}

describe("the layer cues", () => {
  it("makes a cue for the layers a person opens: dialogs, sheets, menus, popovers, selects", () => {
    const opens = (["dialog", "sheet", "inspector", "popover", "menu", "context-menu", "select", "palette"] as LayerKind[])
      .map((kind) => layerSound("open", { kind }));
    expect(opens).toEqual(Array(8).fill("layerOpen"));
    for (const kind of ["dialog", "menu", "popover", "select"] as LayerKind[]) {
      expect(layerSound("close", { kind })).toBe("layerClose");
    }
  });

  it("makes none for tooltips, hover cards and comboboxes, which open on hover or while typing", () => {
    for (const kind of ["tooltip", "hover-card", "combobox"] as LayerKind[]) {
      expect(layerSound("open", { kind })).toBeNull();
      expect(layerSound("close", { kind })).toBeNull();
    }
  });

  it("warns for a confirmation and opens every other dialog plainly", () => {
    expect(layerSound("open", { kind: "dialog", alert: true })).toBe("confirmOpen");
    expect(layerSound("open", { kind: "dialog", alert: false })).toBe("layerOpen");
    expect(layerSound("open", { kind: "dialog" })).toBe("layerOpen");
    expect(layerSound("close", { kind: "dialog", alert: true })).toBe("layerClose");
  });
});

describe("the layer stack tells its host", () => {
  it("that a layer opened, with its kind and whether it is a confirmation", () => {
    const { stack, announce, options } = setup();
    stack.push(options({ kind: "dialog", alert: true, modal: true }));
    stack.push(options({ kind: "menu" }));
    expect(announce.mock.calls.map(([change, layer]) => [change, layer.kind, layer.alert])).toEqual([
      ["open", "dialog", true],
      ["open", "menu", undefined],
    ]);
  });

  it("that a layer began its exit, once, and not again when it is removed after it", () => {
    const { stack, announce, options } = setup();
    const handle = stack.push(options({ kind: "dialog", modal: true }));
    announce.mockClear();
    handle.update({ closing: true });
    expect(announce.mock.calls.map(([change]) => change)).toEqual(["close"]);
    handle.update({ closing: true });
    handle.remove();
    expect(announce).toHaveBeenCalledTimes(1);
  });

  it("that a layer with no exit went, when it is removed", () => {
    const { stack, announce, options } = setup();
    const handle = stack.push(options({ kind: "popover" }));
    announce.mockClear();
    handle.remove();
    handle.remove();
    expect(announce.mock.calls.map(([change, layer]) => [change, layer.kind])).toEqual([["close", "popover"]]);
  });

  it("nothing for a change that leaves the layer as it was", () => {
    const { stack, announce, options } = setup();
    const handle = stack.push(options({ kind: "dialog", modal: true }));
    announce.mockClear();
    handle.update({ modal: true });
    handle.update({ closing: false });
    expect(announce).not.toHaveBeenCalled();
  });

  it("nothing more for a layer that was removed already", () => {
    const { stack, announce, options } = setup();
    const handle = stack.push(options({ kind: "menu" }));
    handle.remove();
    announce.mockClear();
    handle.update({ closing: true });
    expect(announce).not.toHaveBeenCalled();
  });

  it("works without a host that listens", () => {
    const host: LayerStackHost = {
      listen: () => () => undefined,
      applyInert: () => undefined,
      activeElement: () => null,
      tabbables: () => [],
      containerOf: (element) => element,
    };
    const stack = createLayerStack(host);
    const handle = stack.push({ kind: "menu", element: () => null, onDismiss: () => undefined });
    expect(() => handle.remove()).not.toThrow();
  });
});
