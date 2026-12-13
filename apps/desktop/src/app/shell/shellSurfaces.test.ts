import { afterEach, describe, expect, it, vi } from "vitest";
import { coverApp } from "../../features/lock/lockDom";
import { appliedAppearanceStore, writeEffective } from "../../shared/theme/applyAppearance";
import { LOOK_IDS, LOOKS, type LookId } from "../../shared/theme/experiences";
import { windowAttention } from "../notifications/windowAttention";
import { watchShellSurfaces } from "./shellSurfaces";

const initial = appliedAppearanceStore.getState();
let stop = () => {};

afterEach(() => {
  stop();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  appliedAppearanceStore.setState(initial);
});

function shellFor(look: LookId) {
  const { experience, scheme } = LOOKS[look];
  const effective = { ...initial.effective, experience, look, scheme };
  appliedAppearanceStore.setState({ effective });
  const attrs = new Map<string, string>();
  const classes = new Set<string>(["platform"]);
  let changed = () => {};
  const root = {
    classList: {
      [Symbol.iterator]: () => classes.values(),
      add: (...names: string[]) => names.forEach((name) => classes.add(name)),
      remove: (name: string) => classes.delete(name),
      contains: (name: string) => classes.has(name),
    },
    dataset: {} as DOMStringMap,
    style: { setProperty: vi.fn(), removeProperty: vi.fn() },
    hasAttribute: (key: string) => attrs.has(key),
    getAttribute: (key: string) => attrs.get(key) ?? null,
    setAttribute(key: string, value: string) { attrs.set(key, value); changed(); },
    removeAttribute(key: string) { attrs.delete(key); changed(); },
  };
  const doc = Object.assign(new EventTarget(), { documentElement: root, hidden: false, getElementById: () => null });
  const win = new EventTarget();
  const panel = () => Object.assign(new EventTarget(), {
    ownerDocument: doc, isConnected: true, clientWidth: 800, clientHeight: 600, visibility: "visible",
  });
  const shell = panel(), stage = { current: panel() }, context = { current: panel() };
  const observed = new Set<Element>();
  let resize = () => {}, focus = () => {};
  vi.stubGlobal("window", win);
  vi.stubGlobal("document", doc);
  vi.stubGlobal("getComputedStyle", (element: ReturnType<typeof panel>) => ({ visibility: element.visibility }));
  vi.stubGlobal("MutationObserver", class {
    constructor(deliver: () => void) { changed = deliver; }
    observe() {}
    disconnect() { changed = () => {}; }
  });
  vi.stubGlobal("ResizeObserver", class {
    constructor(deliver: () => void) { resize = deliver; }
    observe(element: Element) { observed.add(element); }
    unobserve(element: Element) { observed.delete(element); }
    disconnect() { observed.clear(); }
  });
  vi.spyOn(windowAttention, "onAttended").mockImplementation((listener) => {
    focus = listener;
    return () => { focus = () => {}; };
  });
  writeEffective(effective, root as unknown as HTMLElement);
  const measure = vi.fn(() => stage.current.clientWidth);
  stop = watchShellSurfaces(shell as unknown as HTMLElement,
    stage as unknown as { current: HTMLElement }, context as unknown as { current: HTMLElement }, measure);
  const expectLook = () => {
    expect(classes).toEqual(new Set(["platform", `hub-exp-${experience}`, `hub-look-${look}`]));
    expect(root.dataset.hubMaterial).toBe(effective.material);
  };
  return { doc, win, stage, context, shell, panel, root, classes, observed, measure, expectLook,
    resize: () => resize(), focus: () => focus() };
}

describe.each(LOOK_IDS)("retained %s shell", (look) => {
  it("preserves the visible layout through lock and refreshes the applied material on unlock", () => {
    const f = shellFor(look);
    const unlock = coverApp(f.doc);
    f.stage.current.clientWidth = 0;
    f.classes.delete(`hub-look-${look}`);
    delete f.root.dataset.hubMaterial;
    f.resize();
    f.focus();
    expect(f.measure).toHaveBeenCalledOnce();
    f.stage.current.clientWidth = 800;
    unlock();
    f.expectLook();
    expect(f.measure).toHaveBeenCalledTimes(2);
    expect(f.measure).toHaveLastReturnedWith(800);
  });

  it("retires a replaced panel across hide and show without needing a resize", () => {
    const f = shellFor(look);
    f.doc.hidden = true;
    const old = f.context.current;
    old.isConnected = false;
    f.context.current = f.panel();
    f.resize();
    expect(f.measure).toHaveBeenCalledOnce();
    f.doc.hidden = false;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    expect([...f.observed]).toContain(f.context.current);
    expect([...f.observed]).not.toContain(old);
    expect(f.measure).toHaveBeenCalledTimes(2);
    f.expectLook();
  });

  it("recovers from sleep, native focus and page restoration and cleans up", () => {
    const f = shellFor(look);
    f.shell.clientHeight = 0;
    f.resize();
    f.doc.dispatchEvent(new Event("resume"));
    expect(f.measure).toHaveBeenCalledOnce();
    f.shell.clientHeight = 600;
    f.classes.delete(`hub-exp-${LOOKS[look].experience}`);
    f.doc.dispatchEvent(new Event("resume"));
    f.expectLook();
    expect(f.measure).toHaveBeenCalledTimes(2);
    f.focus();
    f.win.dispatchEvent(new Event("pageshow"));
    expect(f.measure).toHaveBeenCalledTimes(4);
    stop();
    f.doc.dispatchEvent(new Event("resume"));
    f.focus();
    f.resize();
    expect(f.observed.size).toBe(0);
    expect(f.measure).toHaveBeenCalledTimes(4);
  });
});
