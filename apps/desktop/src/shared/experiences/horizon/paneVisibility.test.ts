import { afterEach, describe, expect, it, vi } from "vitest";

import { coverApp } from "../../../features/lock/lockDom";
import { windowAttention } from "../../../app/notifications/windowAttention";
import { switchStatusStore } from "../../theme/experienceSwitch";
import { portalStore } from "../../ui/portal/portalStore";
import { paintPanes, watchHorizonPanes } from "./decor/WorldBackdrop";
import { followArtworkBox } from "../../ui/portal/surfaceVisibility";
import { frostShown } from "./world";
import { GLASS_PANES, slotView } from "./portal/layers";

const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
const cleanups: Array<() => void> = [];

function fixture() {
  type MutationDelivery = (records: Partial<MutationRecord>[]) => void;
  const mutations = new Map<object, Map<MutationDelivery, string[]>>();
  class Box extends EventTarget {
    attributes = new Map<string, string>();
    parentElement: Box | null = null;
    isConnected = true;
    visible = true;
    constructor(public left: number, public width: number) { super(); }
    get offsetWidth() { return this.width; }
    get clientWidth() { return this.width; }
    clientHeight = 600;
    getBoundingClientRect() { return { left: this.left, top: 10, width: this.width, height: 600 }; }
    getAttribute(key: string) { return this.attributes.get(key) ?? null; }
    hasAttribute(key: string) { return this.attributes.has(key); }
    setAttribute(key: string, value: string) { this.attributes.set(key, value); this.change(key); }
    removeAttribute(key: string) { this.attributes.delete(key); this.change(key); }
    change(key: string) {
      for (const [fn, filter] of mutations.get(this) ?? []) if (filter.includes(key)) fn([{ attributeName: key }]);
    }
  }
  const html = new Box(0, 1220), shell = new Box(0, 1220), title = new Box(0, 1220);
  const doc = Object.assign(new EventTarget(), { documentElement: html, hidden: false, getElementById: () => null });
  const win = new EventTarget();
  const rail = new Box(12, 52), nav = new Box(76, 285), stage = new Box(373, 503);
  const sheet = new Box(888, 320), cell = new Box(888, 320), pill = new Box(960, 120);
  sheet.parentElement = cell;
  const find = (selector: string) => {
    if (selector.includes("sysnav")) return rail;
    if (selector.includes("titlebar")) return title;
    if (selector.includes("status-pill")) return pill;
    if (selector.includes('"nav"')) return nav;
    if (selector.includes('"stage"')) return stage;
    if (selector.includes('"context"')) return sheet;
    return null;
  };
  const layout = Object.assign(new Box(0, 1220), {
    querySelector: find,
    querySelectorAll: (selector: string) => find(selector) ? [find(selector)] : [],
  });
  const canvases: HTMLCanvasElement[] = [];
  const world = Object.assign(new Box(0, 1220), {
    closest: (selector: string) => selector.includes("layout") ? layout : shell,
    ownerDocument: doc, querySelectorAll: () => canvases,
  });
  let resize = () => {};
  vi.stubGlobal("ResizeObserver", class {
    constructor(deliver: () => void) { resize = deliver; }
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  vi.stubGlobal("MutationObserver", class {
    constructor(private deliver: MutationDelivery) {}
    observe(node: object, options: MutationObserverInit) {
      if (!mutations.has(node)) mutations.set(node, new Map());
      mutations.get(node)!.set(this.deliver, options.attributeFilter ?? []);
    }
    disconnect() { for (const listeners of mutations.values()) listeners.delete(this.deliver); }
  });
  vi.stubGlobal("document", doc);
  vi.stubGlobal("window", win);
  vi.stubGlobal("getComputedStyle", (node: Box) => ({
    visibility: !node.visible || html.hasAttribute("data-app-locked") ? "hidden" : "visible",
    borderTopLeftRadius: "18px",
  }));
  let focus = () => {};
  const attended = vi.spyOn(windowAttention, "attended").mockReturnValue(true);
  vi.spyOn(windowAttention, "onAttended").mockImplementation((listener) => {
    focus = listener;
    return () => { focus = () => {}; };
  });
  const slots = [0, 1].map(() => {
    const groups = Object.fromEntries(GLASS_PANES.map((name) => {
      const frost = { hidden: true } as HTMLCanvasElement;
      canvases.push(frost);
      return [name, { hidden: true, style: {} as CSSStyleDeclaration, querySelector: () => frost }];
    }));
    const slot = { querySelector: (selector: string) => groups[/data-pane="(\w+)"/.exec(selector)?.[1] ?? ""] ?? {} };
    return { groups, slot: slot as unknown as HTMLElement };
  });
  const publish = vi.fn((panes: Parameters<typeof paintPanes>[1]) => {
    for (const { slot } of slots) paintPanes(slotView(slot), panes, null, { width: 1220, height: 600, dpr: 1 });
  });
  const stop = watchHorizonPanes(world as unknown as HTMLElement, publish);
  cleanups.push(stop);
  resize();
  const expectAll = (width: number) => {
    for (const { groups } of slots) {
      for (const name of GLASS_PANES) expect(groups[name].hidden, name).toBe(false);
      expect(groups.nav.style.width).toBe(`${width}px`);
    }
  };
  return { doc, win, html, shell, world, nav, stage, rail, sheet, cell, pill, slots, resize, publish, stop, expectAll,
    blur: () => attended.mockReturnValue(false),
    focus: () => { attended.mockReturnValue(true); focus(); } };
}

afterEach(() => {
  for (const stop of cleanups.splice(0)) stop();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  portalStore.setState({ phase: "idle" });
  switchStatusStore.setState({ phase: "idle" });
});

describe("Horizon pane lifetime", () => {
  it("keeps both slots through a background lock and repaints only after the paused world has a box", async () => {
    const f = fixture();
    await flush();
    f.expectAll(285);
    const canvases = f.world.querySelectorAll();
    for (const canvas of canvases) frostShown.set(canvas, "painted");
    f.blur();
    f.doc.hidden = true;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    const unlock = coverApp(f.doc);
    f.world.width = f.nav.width = f.cell.width = 0;
    f.resize();
    unlock();
    f.doc.hidden = false;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    f.focus();
    await flush();
    f.expectAll(285);
    expect(canvases.every((canvas) => frostShown.has(canvas))).toBe(true);
    f.world.width = 1220;
    f.nav.width = 300;
    f.cell.width = 320;
    f.resize();
    expect(canvases.some((canvas) => frostShown.has(canvas))).toBe(false);
    await flush();
    f.expectAll(300);
  });

  it("retains both slots while locked and repaints at unlock without another resize", async () => {
    const f = fixture();
    await flush();
    f.expectAll(285);
    const unlock = coverApp(f.doc);
    f.nav.width = 312;
    f.resize();
    await flush();
    f.expectAll(285);
    unlock();
    await flush();
    f.expectAll(312);
  });

  it("does not publish hidden or zero-size geometry and recovers on show or native focus", async () => {
    const f = fixture();
    await flush();
    f.doc.hidden = true;
    f.world.width = f.nav.width = 0;
    f.resize();
    await flush();
    f.expectAll(285);
    f.doc.hidden = false;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    await flush();
    f.expectAll(285);
    f.world.width = 1220;
    f.nav.width = 295;
    f.focus();
    await flush();
    f.expectAll(295);
  });

  it("invalidates both slots' same-size frost before the first measurement after unlock", async () => {
    const f = fixture();
    await flush();
    const canvases = f.world.querySelectorAll();
    expect(canvases).toHaveLength(GLASS_PANES.length * 2);
    for (const canvas of canvases) frostShown.set(canvas, "before-lock");
    const unlock = coverApp(f.doc);
    f.resize();
    await flush();
    expect(canvases.every((canvas) => frostShown.has(canvas))).toBe(true);
    unlock();
    // The old cache must already be gone before paintPanes can skip a matching box.
    expect(canvases.some((canvas) => frostShown.has(canvas))).toBe(false);
    await flush();
    f.expectAll(285);
  });

  it("retains the backdrop when the world returns before its panel content", async () => {
    const f = fixture();
    await flush();
    f.expectAll(285);
    const unlock = coverApp(f.doc);
    f.nav.width = 0;
    f.stage.visible = false;
    unlock();
    await flush();
    f.expectAll(285);
    f.nav.width = 315;
    f.stage.visible = true;
    f.resize();
    await flush();
    f.expectAll(315);
  });

  it("recovers from an initially hidden window and a look change at the same window size", async () => {
    const f = fixture();
    f.doc.hidden = true;
    await flush();
    expect(f.publish).not.toHaveBeenCalled();
    f.doc.hidden = false;
    f.doc.dispatchEvent(new Event("visibilitychange"));
    await flush();
    f.expectAll(285);
    switchStatusStore.setState({ phase: "animating" });
    f.nav.width = 260;
    switchStatusStore.setState({ phase: "idle" });
    await flush();
    f.expectAll(260);
  });

  it("refreshes on wake and pageshow, and drops queued work after disposal", async () => {
    const f = fixture();
    await flush();
    f.nav.width = 300;
    f.doc.dispatchEvent(new Event("resume"));
    await flush();
    f.expectAll(300);
    f.nav.width = 308;
    f.win.dispatchEvent(new Event("pageshow"));
    await flush();
    f.expectAll(308);
    f.publish.mockClear();
    f.resize();
    f.stop();
    f.focus();
    f.doc.dispatchEvent(new Event("resume"));
    await flush();
    expect(f.publish).not.toHaveBeenCalled();
  });

  it("updates a repositioned rail, skips hidden pills and measures the dock cell instead of its translating sheet", async () => {
    const f = fixture();
    await flush();
    f.rail.left = 22;
    f.pill.visible = false;
    f.sheet.left = 1170;
    f.rail.change("style");
    await flush();
    for (const { groups } of f.slots) {
      expect(groups.ornament.style.left).toBe("22px");
      expect(groups.pills.hidden).toBe(true);
      expect(groups.context.style.left).toBe("888px");
    }
  });

  it("gives the compact drawer its own surface and removes the baked nav when folded", async () => {
    const f = fixture();
    await flush();
    for (const mode of ["open", "closed"]) {
      f.nav.setAttribute("data-drawer", mode);
      f.shell.setAttribute("data-drawer", mode);
      await flush();
      for (const { groups } of f.slots) expect(groups.nav.hidden).toBe(true);
    }
    f.nav.removeAttribute("data-drawer");
    f.shell.removeAttribute("data-drawer");
    f.shell.setAttribute("data-nav-collapsed", "");
    await flush();
    for (const { groups } of f.slots) expect(groups.nav.hidden).toBe(true);
    f.shell.removeAttribute("data-nav-collapsed");
    await flush();
    f.expectAll(285);
  });

  it("refreshes retained mobile artwork after its own box changes or becomes visible", async () => {
    const f = fixture();
    await flush();
    const phone = f.sheet;
    phone.width = 0;
    const measured: number[] = [];
    const stop = followArtworkBox(phone as unknown as HTMLElement, () => measured.push(phone.clientWidth));
    cleanups.push(stop);
    expect(measured).toEqual([]);
    phone.width = 330;
    f.cell.change("data-shown");
    expect(measured).toEqual([330]);
    const unlock = coverApp(f.doc);
    phone.width = 345;
    f.cell.change("data-shown");
    expect(measured).toEqual([330]);
    unlock();
    phone.dispatchEvent(new Event("contextrestored"));
    expect(measured).toEqual([330, 345, 345]);
    stop();
    f.cell.change("data-shown");
    expect(measured).toHaveLength(3);
  });

  it("waits for Space travel to settle if the window unlocks during a reveal", async () => {
    const f = fixture();
    await flush();
    const unlock = coverApp(f.doc);
    portalStore.setState({ phase: "reveal" });
    f.nav.width = 30;
    unlock();
    await flush();
    f.expectAll(285);
    f.nav.width = 320;
    portalStore.setState({ phase: "settle" });
    await flush();
    f.expectAll(320);
  });
});
