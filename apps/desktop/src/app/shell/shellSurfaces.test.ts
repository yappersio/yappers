import { afterEach, describe, expect, it, vi } from "vitest";
import { coverApp } from "../../features/lock/lockDom";
import { appliedAppearanceStore, writeEffective } from "../../shared/theme/applyAppearance";
import { LOOK_IDS, LOOKS, type LookId } from "../../shared/theme/experiences";
import { createWindowAttention, windowAttention } from "../notifications/windowAttention";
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
  let changed = (_name: string) => {};
  let queued: Partial<MutationRecord>[] | null = null;
  let deliver = (_records: Partial<MutationRecord>[]) => {};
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
    setAttribute(key: string, value: string) { attrs.set(key, value); changed(key); },
    removeAttribute(key: string) { attrs.delete(key); changed(key); },
  };
  const doc = Object.assign(new EventTarget(), { documentElement: root, hidden: false, getElementById: () => null });
  const win = new EventTarget();
  const panel = () => Object.assign(new EventTarget(), {
    ownerDocument: doc, isConnected: true, clientWidth: 800, clientHeight: 600, visibility: "visible",
  });
  const shell = panel(), stage = { current: panel() }, context = { current: panel() };
  const observed = new Set<Element>();
  let resize = () => {}, signal = (_focused: boolean) => {};
  vi.stubGlobal("window", win);
  vi.stubGlobal("document", doc);
  vi.stubGlobal("getComputedStyle", (element: ReturnType<typeof panel>) => ({ visibility: element.visibility }));
  vi.stubGlobal("MutationObserver", class {
    constructor(callback: (records: Partial<MutationRecord>[]) => void) {
      deliver = callback;
      changed = (attributeName) => {
        if (queued) queued.push({ attributeName });
        else deliver([{ attributeName }]);
      };
    }
    observe() {}
    disconnect() { changed = () => {}; }
  });
  vi.stubGlobal("ResizeObserver", class {
    constructor(deliver: () => void) { resize = deliver; }
    observe(element: Element) { observed.add(element); }
    unobserve(element: Element) { observed.delete(element); }
    disconnect() { observed.clear(); }
  });
  // WebView2 can report a visible, focused page after a native Alt+Tab.
  const attention = createWindowAttention({
    visible: () => !doc.hidden,
    hasFocus: () => true,
    followVisibility: (notify) => doc.addEventListener("visibilitychange", notify),
    followFocus: (notify) => { signal = notify; },
  });
  vi.spyOn(windowAttention, "onAttended").mockImplementation(attention.onAttended);
  vi.spyOn(windowAttention, "attended").mockImplementation(attention.attended);
  writeEffective(effective, root as unknown as HTMLElement);
  const measure = vi.fn(() => stage.current.clientWidth);
  stop = watchShellSurfaces(shell as unknown as HTMLElement,
    stage as unknown as { current: HTMLElement }, context as unknown as { current: HTMLElement }, measure);
  const expectLook = () => {
    expect(classes).toEqual(new Set(["platform", `hub-exp-${experience}`, `hub-look-${look}`]));
    expect(root.dataset.hubMaterial).toBe(effective.material);
  };
  return { doc, win, stage, context, shell, panel, root, classes, observed, measure, expectLook,
    pause() { queued = []; },
    resume() {
      const changes = queued;
      queued = null;
      if (changes) deliver(changes);
    },
    resize: () => resize(), blur: () => signal(false), focus: () => signal(true) };
}

describe.each(LOOK_IDS)("retained %s shell", (look) => {
  it("preserves the visible layout through lock and refreshes the applied material on unlock", () => {
    const f = shellFor(look);
    const unlock = coverApp(f.doc);
    f.blur();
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

  it("waits for native focus when a background lock ends while the page still reports visible", () => {
    const f = shellFor(look);
    f.blur();
    // A second screen can still show a window which hasn't locked.
    f.resize();
    expect(f.measure).toHaveBeenCalledTimes(2);
    f.measure.mockClear();
    f.pause();
    const unlock = coverApp(f.doc);
    f.stage.current.clientWidth = 0;
    f.resize();
    unlock();
    f.resume();
    // The shell can return before the side panels do.
    f.stage.current.clientWidth = 800;
    f.context.current.clientWidth = 0;
    f.resize();
    expect(f.measure).not.toHaveBeenCalled();
    f.context.current.clientWidth = 300;
    f.focus();
    f.expectLook();
    expect(f.measure).toHaveBeenCalledOnce();
  });

  it("recovers after Alt+Tab, hidden idle lock, foreground, then unlock before the first usable layout", () => {
    const f = shellFor(look);
    f.blur();
    f.doc.hidden = true;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    const unlock = coverApp(f.doc);
    f.shell.clientWidth = 0;
    f.stage.current.clientHeight = 0;
    f.classes.delete(`hub-look-${look}`);
    f.doc.hidden = false;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    f.focus();
    f.resize();
    unlock();
    f.resize();
    expect(f.measure).toHaveBeenCalledOnce();
    // The look supplies geometry, so its CSS must return even before the
    // renderer can give us a nonzero size.
    f.expectLook();
    // While rendering was paused, the stage host was replaced. Only a
    // resize delivery follows, with no further focus or visibility event.
    const old = f.stage.current;
    old.isConnected = false;
    f.stage.current = f.panel();
    f.shell.clientWidth = 800;
    f.resize();
    expect([...f.observed]).toContain(f.stage.current);
    expect([...f.observed]).not.toContain(old);
    expect(f.measure).toHaveBeenCalledTimes(2);
    f.expectLook();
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
    f.blur();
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
