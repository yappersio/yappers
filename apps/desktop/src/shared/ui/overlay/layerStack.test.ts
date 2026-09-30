import { describe, expect, it, vi } from "vitest";

import { createLayerStack, type LayerEntryOptions, type LayerStackHost } from "./layerStack";

/** A node with `contains`, standing in for a DOM element. */
class FakeNode {
  readonly children: FakeNode[] = [];
  constructor(
    readonly name: string,
    readonly parent?: FakeNode,
  ) {
    parent?.children.push(this);
  }
  /** The outermost ancestor: the layer root in these fakes. */
  root(): FakeNode {
    return this.parent === undefined ? this : this.parent.root();
  }
  contains(other: FakeNode): boolean {
    return other === this || this.children.some((child) => child.contains(other));
  }
}

function setup(
  focus: { active: FakeNode | null; tabbables: FakeNode[] } = { active: null, tabbables: [] },
  aboveLayers: (target: unknown) => boolean = () => false,
) {
  let keydown: ((event: KeyboardEvent) => void) | null = null;
  let pointerdown: ((event: PointerEvent) => void) | null = null;
  const inert: (FakeNode | null)[] = [];
  const host: LayerStackHost = {
    listen(onKeyDown, onPointerDown) {
      keydown = onKeyDown;
      pointerdown = onPointerDown;
      return () => {
        keydown = null;
        pointerdown = null;
      };
    },
    applyInert: (live) => inert.push(live as unknown as FakeNode | null),
    activeElement: () => focus.active as unknown as HTMLElement | null,
    tabbables: () => focus.tabbables as unknown as HTMLElement[],
    containerOf: (element) => (element as unknown as FakeNode).root() as unknown as Element,
    aboveLayers,
  };
  const stack = createLayerStack(host);
  const escape = (overrides: Partial<KeyboardEvent> = {}) => {
    const event = {
      key: "Escape",
      shiftKey: false,
      ctrlKey: false,
      altKey: false,
      metaKey: false,
      isComposing: false,
      preventDefault: vi.fn(),
      stopPropagation: vi.fn(),
      ...overrides,
    };
    keydown?.(event as unknown as KeyboardEvent);
    return event;
  };
  const press = (target: FakeNode) => {
    const event = { target } as unknown as PointerEvent;
    pointerdown?.(event);
    return event;
  };
  return { stack, escape, press, inert, listening: () => keydown !== null && pointerdown !== null };
}

// The stack only checks `instanceof Node` on press targets; the fake stands in for it.
(globalThis as { Node?: unknown }).Node ??= FakeNode;

function layer(element: FakeNode, overrides: Partial<LayerEntryOptions> = {}): LayerEntryOptions {
  return {
    kind: "popover",
    element: () => element as unknown as Element,
    onDismiss: vi.fn(),
    ...overrides,
  };
}

describe("layer stack", () => {
  it("listens only while it holds an entry", () => {
    const { stack, listening } = setup();
    expect(listening()).toBe(false);
    const handle = stack.push(layer(new FakeNode("a")));
    expect(listening()).toBe(true);
    handle.remove();
    expect(listening()).toBe(false);
  });

  it("routes Escape to the top entry only and consumes it", () => {
    const { stack, escape } = setup();
    const below = layer(new FakeNode("sheet"), { kind: "sheet" });
    const top = layer(new FakeNode("menu"), { kind: "menu" });
    stack.push(below);
    stack.push(top);
    const event = escape();
    expect(top.onDismiss).toHaveBeenCalledWith("escape");
    expect(below.onDismiss).not.toHaveBeenCalled();
    expect(event.preventDefault).toHaveBeenCalled();
    expect(event.stopPropagation).toHaveBeenCalled();
  });

  it("lets an unhandled Escape travel on and ignores IME composition", () => {
    const { stack, escape } = setup();
    const entry = layer(new FakeNode("inspector"), { kind: "inspector", onEscape: () => false });
    stack.push(entry);
    expect(escape().preventDefault).not.toHaveBeenCalled();
    const composing = escape({ isComposing: true });
    expect(composing.preventDefault).not.toHaveBeenCalled();
  });

  it("swallows Escape while the top entry is locked", () => {
    const { stack, escape } = setup();
    const entry = layer(new FakeNode("dialog"), { kind: "dialog", modal: true, locked: () => true });
    stack.push(entry);
    const event = escape();
    expect(entry.onDismiss).not.toHaveBeenCalled();
    expect(event.preventDefault).toHaveBeenCalled();
  });

  it("dismisses the top entry on an outside press, never on an inside one", () => {
    const { stack, press } = setup();
    const page = new FakeNode("page");
    const surface = new FakeNode("popover");
    const trigger = new FakeNode("trigger", page);
    const entry = layer(surface, { inside: (target) => trigger.contains(target as unknown as FakeNode) });
    stack.push(entry);
    press(new FakeNode("row", surface));
    press(trigger);
    expect(entry.onDismiss).not.toHaveBeenCalled();
    press(page);
    expect(entry.onDismiss).toHaveBeenCalledWith("outside-press");
  });

  it("bubbles an outside press through a menu tree while it is outside each level", () => {
    const { stack, press } = setup();
    const rootMenu = new FakeNode("root");
    const subMenu = new FakeNode("sub");
    const root = layer(rootMenu, { kind: "menu" });
    const rootHandle = stack.push(root);
    const sub = layer(subMenu, { kind: "menu", parent: rootHandle });
    stack.push(sub);
    press(new FakeNode("row", rootMenu));
    expect(sub.onDismiss).toHaveBeenCalledTimes(1);
    expect(root.onDismiss).not.toHaveBeenCalled();
    press(new FakeNode("elsewhere"));
    expect(sub.onDismiss).toHaveBeenCalledTimes(2);
    expect(root.onDismiss).toHaveBeenCalledTimes(1);
  });

  it("closes transient tooltips on every press and passes the press on", () => {
    const { stack, press } = setup();
    const popover = layer(new FakeNode("popover"));
    const tooltip = layer(new FakeNode("tooltip"), { kind: "tooltip", transient: true });
    stack.push(popover);
    stack.push(tooltip);
    press(new FakeNode("elsewhere"));
    expect(tooltip.onDismiss).toHaveBeenCalledWith("outside-press");
    expect(popover.onDismiss).toHaveBeenCalledWith("outside-press");
  });

  it("never light-dismisses modals, sheets or inspectors", () => {
    const { stack, press } = setup();
    const sheet = layer(new FakeNode("sheet"), { kind: "sheet" });
    stack.push(sheet);
    press(new FakeNode("elsewhere"));
    expect(sheet.onDismiss).not.toHaveBeenCalled();
    const dialog = layer(new FakeNode("dialog"), { kind: "dialog", modal: true });
    stack.push(dialog);
    press(new FakeNode("elsewhere"));
    expect(dialog.onDismiss).not.toHaveBeenCalled();
  });

  it("counts modal depth, applies inertness for the top modal and notifies", () => {
    const { stack, inert } = setup();
    const listener = vi.fn();
    stack.subscribe(listener);
    const first = new FakeNode("dialog-1");
    const second = new FakeNode("dialog-2");
    const a = stack.push(layer(first, { kind: "dialog", modal: true }));
    const menu = stack.push(layer(new FakeNode("menu"), { kind: "menu" }));
    const b = stack.push(layer(second, { kind: "dialog", modal: true }));
    expect(stack.modalDepth()).toBe(2);
    expect(inert).toEqual([first, second]);
    b.remove();
    expect(stack.modalDepth()).toBe(1);
    expect(inert.at(-1)).toBe(first);
    menu.remove();
    a.remove();
    expect(inert.at(-1)).toBeNull();
    expect(listener).toHaveBeenCalledTimes(6);
  });

  it("closes only the floating kinds at a switch or portal Freeze, top first", () => {
    const { stack } = setup();
    const order: string[] = [];
    const record = (name: string) => vi.fn(() => order.push(name));
    stack.push(layer(new FakeNode("dialog"), { kind: "dialog", modal: true, onDismiss: record("dialog") }));
    stack.push(layer(new FakeNode("select"), { kind: "select", onDismiss: record("select") }));
    stack.push(layer(new FakeNode("tooltip"), { kind: "tooltip", onDismiss: record("tooltip") }));
    stack.closeFloating("freeze");
    expect(order).toEqual(["tooltip", "select"]);
  });

  it("keeps Tab inside the top modal, wrapping at both ends", () => {
    const dialog = new FakeNode("dialog");
    const focused: FakeNode[] = [];
    const first = new FakeNode("first", dialog);
    const last = new FakeNode("last", dialog);
    const focusable = [first, last].map((node) => Object.assign(node, { focus: () => focused.push(node) }));
    const focus = { active: last as FakeNode | null, tabbables: focusable };
    const { stack, escape } = setup(focus);
    stack.push(layer(dialog, { kind: "dialog", modal: true }));
    const forward = escape({ key: "Tab" });
    expect(forward.preventDefault).toHaveBeenCalled();
    expect(focused.at(-1)).toBe(first);
    focus.active = first;
    const backward = escape({ key: "Tab", shiftKey: true });
    expect(backward.preventDefault).toHaveBeenCalled();
    expect(focused.at(-1)).toBe(last);
    focus.active = new FakeNode("outside");
    escape({ key: "Tab" });
    expect(focused.at(-1)).toBe(first);
    focus.active = first;
    expect(escape({ key: "Tab" }).preventDefault).not.toHaveBeenCalled();
  });

  it("marks a press it used, so a dialog's backdrop ignores the press that closed a select over it", () => {
    const { stack, press } = setup();
    const dialog = new FakeNode("dialog");
    const scrim = new FakeNode("scrim", dialog);
    const select = layer(new FakeNode("listbox"), { kind: "select" });
    stack.push(layer(dialog, { kind: "dialog", modal: true }));
    const selectHandle = stack.push(select);
    const first = press(scrim);
    expect(select.onDismiss).toHaveBeenCalledWith("outside-press");
    expect(stack.consumedPress(first)).toBe(true);
    selectHandle.remove();
    const second = press(scrim);
    expect(stack.consumedPress(second)).toBe(false);
  });

  it("skips a closing entry for keys, presses and inertness while still counting its depth", () => {
    const { stack, escape, inert } = setup();
    const lower = new FakeNode("dialog-1");
    const upper = new FakeNode("dialog-2");
    const below = layer(lower, { kind: "dialog", modal: true });
    const above = layer(upper, { kind: "dialog", modal: true });
    stack.push(below);
    const top = stack.push(above);
    top.update({ closing: true });
    expect(stack.modalDepth()).toBe(2);
    expect(inert.at(-1)).toBe(lower);
    expect(stack.top()?.kind).toBe("dialog");
    escape();
    expect(above.onDismiss).not.toHaveBeenCalled();
    expect(below.onDismiss).toHaveBeenCalledWith("escape");
  });

  it("falls back to the next lower modal while the top one's element is not attached yet", () => {
    const { stack, inert } = setup();
    const lower = new FakeNode("dialog-1");
    let attached: FakeNode | null = null;
    stack.push(layer(lower, { kind: "dialog", modal: true }));
    stack.push({ ...layer(lower), kind: "dialog", modal: true, element: () => attached as unknown as Element });
    expect(inert).toEqual([lower]);
    attached = new FakeNode("dialog-2");
    stack.refresh();
    expect(inert.at(-1)).toBe(attached);
  });

  it("turns an open sheet modal and back without registering it again", () => {
    const { stack, inert, press } = setup();
    const sheet = new FakeNode("sheet");
    const options = layer(sheet, { kind: "sheet", dismissOnOutsidePress: true });
    const handle = stack.push(options);
    handle.update({ modal: true, dismissOnOutsidePress: false });
    expect(stack.modalDepth()).toBe(1);
    expect(inert.at(-1)).toBe(sheet);
    press(new FakeNode("elsewhere"));
    expect(options.onDismiss).not.toHaveBeenCalled();
    handle.update({ modal: false, dismissOnOutsidePress: true });
    expect(stack.modalDepth()).toBe(0);
    expect(inert.at(-1)).toBeNull();
  });

  it("leaves Tab to a child layer that holds focus inside the modal's root", () => {
    const layerRoot = new FakeNode("modal-root");
    const dialog = new FakeNode("dialog", layerRoot);
    const menu = new FakeNode("menu", layerRoot);
    const row = new FakeNode("row", menu);
    const inside = Object.assign(new FakeNode("field", dialog), { focus: vi.fn() });
    const focus = { active: row as FakeNode | null, tabbables: [inside] };
    const { stack, escape } = setup(focus);
    stack.push(layer(dialog, { kind: "dialog", modal: true }));
    const tab = escape({ key: "Tab" });
    expect(tab.preventDefault).not.toHaveBeenCalled();
    expect(inside.focus).not.toHaveBeenCalled();
    focus.active = null;
    expect(escape({ key: "Tab" }).preventDefault).toHaveBeenCalled();
    expect(inside.focus).toHaveBeenCalled();
  });

  it("records the opener given, else the focused element", () => {
    const { stack } = setup();
    const opener = new FakeNode("button") as unknown as HTMLElement;
    expect(stack.push({ ...layer(new FakeNode("a")), opener }).opener).toBe(opener);
    expect(stack.push(layer(new FakeNode("b"))).opener).toBeNull();
  });

  it("asks every open layer to close at a lock, top first, whatever its kind", () => {
    const { stack } = setup();
    const order: string[] = [];
    const ask = (name: string, kind: LayerEntryOptions["kind"], modal = false) =>
      layer(new FakeNode(name), { kind, modal, onDismiss: (reason) => order.push(`${name}:${reason}`) });
    stack.push(ask("dialog", "dialog", true));
    stack.push(ask("palette", "palette", true));
    const gone = stack.push(ask("gone", "menu"));
    const closing = stack.push(ask("closing", "popover"));
    stack.push(ask("menu", "menu"));
    gone.remove();
    closing.update({ closing: true });
    stack.closeAll("lock");
    expect(order).toEqual(["menu:lock", "palette:lock", "dialog:lock"]);
  });

  it("never lets the lock layer's keys and presses reach a layer left open beneath it", () => {
    const lock = new FakeNode("lock");
    const focus = { active: lock as FakeNode | null, tabbables: [] as FakeNode[] };
    const { stack, escape, press } = setup(focus, (target) => target === lock);
    const dialog = layer(new FakeNode("dialog"), { kind: "dialog", modal: true });
    stack.push(dialog);
    const tab = escape({ key: "Tab", target: lock as unknown as EventTarget });
    expect(tab.preventDefault).not.toHaveBeenCalled();
    escape({ target: lock as unknown as EventTarget });
    expect(dialog.onDismiss).not.toHaveBeenCalled();
    press(lock);
    expect(dialog.onDismiss).not.toHaveBeenCalled();
    // The same keys from anywhere else still reach it.
    escape({ target: new FakeNode("page") as unknown as EventTarget });
    expect(dialog.onDismiss).toHaveBeenCalledWith("escape");
  });
});
