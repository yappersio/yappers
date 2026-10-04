import { describe, expect, it } from "vitest";
import { createSceneParking, SCENE_REGIONS, type SceneParkingEnvironment, type SceneTargets } from "./sceneParking";
import type { HostState } from "../../app/shell/hostMove";

class FakeElement {
  dataset: Record<string, string> = {};
  style = { width: "", height: "" };
  inert = false;
  parentElement: FakeElement | null = null;
  children = new Set<FakeElement>();
  connected = false;
  attributes = new Map<string, string>();
  get isConnected(): boolean { return this.connected || (this.parentElement?.isConnected ?? false); }
  setAttribute(key: string, value: string) { this.attributes.set(key, value); }
  getAttribute(key: string) {
    if (key === "data-scope") return this.dataset.scope ?? null;
    if (key === "data-part") return this.dataset.part ?? null;
    return this.attributes.get(key) ?? null;
  }
  removeAttribute(key: string) { this.attributes.delete(key); }
  remove() { this.parentElement?.children.delete(this); this.parentElement = null; }
  append(child: FakeElement) { child.remove(); child.parentElement = this; this.children.add(child); }
  getBoundingClientRect(): never { throw new Error("dirty layout read"); }
  get scrollTop(): never { throw new Error("dirty scroll read"); }
}
const dom = (element: FakeElement) => element as unknown as HTMLElement;
const fake = (element: HTMLElement) => element as unknown as FakeElement;

function harness() {
  const created: FakeElement[] = [];
  const restored: HostState[] = [];
  const captured: HostState[] = [];
  let canFocus = true;
  const focus = dom(new FakeElement());
  let captureState: HostState = { focus, scrolls: [] };
  const env: SceneParkingEnvironment = {
    create() { const element = new FakeElement(); created.push(element); return dom(element); },
    capture: (host) => {
      if (!host.isConnected) throw new Error("must retain pre-removal snapshot instead of capturing disconnected state");
      captured.push(captureState); return captureState;
    },
    move: (parent, host) => fake(parent).append(fake(host)),
    restore: (state) => { restored.push(state); },
    canRestoreFocus: () => canFocus,
  };
  const parking = createSceneParking("account:A", env);
  const fallback = new FakeElement(); fallback.connected = true;
  const targets: SceneTargets = {};
  for (const region of SCENE_REGIONS) {
    const parent = new FakeElement(); parent.connected = true;
    const bounds = new FakeElement(); bounds.connected = true;
    targets[region] = { parent: dom(parent), bounds: dom(bounds) };
  }
  return { parking, targets, fallback: dom(fallback), created, restored, captured, focus,
    setCapture(state: HostState) { captureState = state; }, blockFocus() { canFocus = false; } };
}

describe("scene parking ownership", () => {
  it("allocates detached regional hosts and connects initially hidden frames only on commit", () => {
    const h = harness();
    expect(h.created).toHaveLength(10);
    expect(h.created.every((element) => !element.isConnected)).toBe(true);
    h.parking.connect(h.targets, h.fallback);
    for (const region of SCENE_REGIONS) {
      expect(h.parking.frames[region].parentElement).toBe(h.targets[region]?.parent);
      expect(h.parking.hosts[region].parentElement).toBe(h.parking.frames[region]);
      expect(h.parking.hosts[region].isConnected).toBe(true);
      expect(h.parking.frames[region].inert).toBe(true);
      expect(h.parking.frames[region].getAttribute("aria-hidden")).toBe("true");
    }
  });

  it("keeps each region's clean bounds distinct without commit or scroll layout reads", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    SCENE_REGIONS.forEach((region, index) => {
      const source = h.targets[region]?.bounds;
      if (source === undefined) throw new Error("missing test bounds");
      h.parking.measure(region, source, 200 + index * 10, 100 + index * 20);
      expect(h.parking.frames[region].style.width).toBe(`${200 + index * 10}px`);
      expect(h.parking.frames[region].style.height).toBe(`${100 + index * 20}px`);
    });
    const active = new FakeElement(); active.connected = true;
    h.parking.adopt("stage", dom(active))();
  });

  it("uses connected cold fallback for unavailable bounds and rejects stale observer delivery", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const previous = h.targets.nav?.bounds;
    if (previous === undefined) throw new Error("missing test bounds");
    h.parking.measure("nav", previous, 260, 440);
    h.parking.reconcile({});
    h.parking.measure("nav", previous, 999, 999);
    expect(h.parking.frames.nav.parentElement).toBe(h.fallback);
    expect(h.parking.frames.nav.dataset.bounds).toBe("cold");
    expect(h.parking.frames.nav.style.width).toBe("0px");
    expect(h.parking.frames.stage.style.height).toBe("0px");
  });

  it("an initially unavailable context has explicit cold zero bounds in its connected fallback", () => {
    const h = harness();
    const { context: unavailable, ...targets } = h.targets;
    expect(unavailable).toBeDefined();
    h.parking.connect(targets, h.fallback);
    expect(h.parking.frames.context.parentElement).toBe(h.fallback);
    expect(h.parking.frames.context.dataset.bounds).toBe("cold");
    expect(h.parking.frames.context.style.width).toBe("0px");
    expect(h.parking.frames.context.style.height).toBe("0px");
    expect(h.parking.hosts.context.isConnected).toBe(true);
  });

  it("never invents warm geometry from a zero or nonfinite region", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const source = h.targets.navHeader?.bounds;
    if (source === undefined) throw new Error("missing test bounds");
    for (const [width, height] of [[0, 80], [260, 0], [NaN, 80], [260, Infinity]]) {
      h.parking.measure("navHeader", source, width, height);
      expect(h.parking.frames.navHeader.dataset.bounds).toBe("cold");
      expect(h.parking.frames.navHeader.style.width).toBe("0px");
    }
  });

  it("an old placeholder cleanup cannot park the new active adoption", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const first = new FakeElement(); first.connected = true;
    const second = new FakeElement(); second.connected = true;
    const oldCleanup = h.parking.adopt("stage", dom(first));
    const cleanup = h.parking.adopt("stage", dom(second));
    oldCleanup();
    expect(h.parking.hosts.stage.parentElement).toBe(dom(second));
    cleanup();
    expect(h.parking.hosts.stage.parentElement).toBe(h.parking.frames.stage);
  });

  it("restores recorded scroll while refusing focus owned by a modal or another region", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const first = new FakeElement(); first.connected = true;
    h.parking.adopt("stage", dom(first))();
    h.blockFocus();
    h.parking.adopt("stage", dom(first));
    expect(h.restored).toEqual([{ focus: null, scrolls: [] }]);
  });

  it("same-parent ABA adoption gives the newer owner an independent cleanup lease", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const parent = new FakeElement(); parent.connected = true;
    const old = h.parking.adopt("stage", dom(parent));
    const current = h.parking.adopt("stage", dom(parent));
    old();
    expect(h.parking.hosts.stage.parentElement).toBe(dom(parent));
    current();
    expect(h.parking.hosts.stage.parentElement).toBe(h.parking.frames.stage);
  });

  it("Strict reconnect rejects old leases and permanent eviction disconnects every owned node", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const active = new FakeElement(); active.connected = true;
    const stale = h.parking.adopt("stage", dom(active));
    h.parking.disconnect();
    expect(h.created.every((element) => !element.isConnected)).toBe(true);
    h.parking.connect(h.targets, h.fallback);
    const current = h.parking.adopt("stage", dom(active));
    stale();
    expect(h.parking.hosts.stage.parentElement).toBe(dom(active));
    current();
    h.parking.disconnect();
    h.parking.adopt("stage", dom(active));
    expect(h.created.every((element) => !element.isConnected)).toBe(true);
  });

  it("physical context removal parks the non-null old parent and restores its clean scroll snapshot on exact reconnection", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const parent = new FakeElement(); parent.connected = true;
    const scrolled = dom(new FakeElement());
    h.parking.adopt("context", dom(parent));
    h.setCapture({ focus: h.focus, scrolls: [[scrolled, 71, 3]] });
    h.parking.remember("context");
    const { context: previous, ...withoutContext } = h.targets;
    expect(previous).toBeDefined();
    parent.connected = false;
    h.parking.reconcile(withoutContext);
    expect(h.parking.hosts.context.isConnected).toBe(true);
    expect(h.parking.hosts.context.parentElement).toBe(h.parking.frames.context);
    expect(h.parking.frames.context.parentElement).toBe(h.fallback);
    h.setCapture({ focus: null, scrolls: [] });
    h.blockFocus(); parent.connected = true;
    h.parking.reconcile(h.targets);
    expect(h.parking.hosts.context.parentElement).toBe(dom(parent));
    expect(h.restored).toEqual([{ focus: null, scrolls: [[scrolled, 71, 3]] }]);
    expect(h.captured).toHaveLength(1);
  });

  it("logical hidden cleanup cancels disconnected adoption so reconnect and late events cannot resurrect it", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const parent = new FakeElement(); parent.connected = true;
    const hide = h.parking.adopt("context", dom(parent));
    h.parking.remember("context");
    parent.connected = false;
    hide();
    expect(h.parking.hosts.context.isConnected).toBe(true);
    expect(h.parking.hosts.context.parentElement).toBe(h.parking.frames.context);
    const captures = h.captured.length;
    h.parking.remember("context");
    parent.connected = true; h.parking.reconcile(h.targets);
    expect(h.parking.hosts.context.parentElement).toBe(h.parking.frames.context);
    expect(h.captured).toHaveLength(captures);
  });

  it("a newer disconnected same-parent lease alone re-adopts and an older cleanup cannot cancel it", () => {
    const h = harness(); h.parking.connect(h.targets, h.fallback);
    const parent = new FakeElement(); parent.connected = true;
    const stale = h.parking.adopt("context", dom(parent));
    parent.connected = false; h.parking.reconcile({});
    const current = h.parking.adopt("context", dom(parent));
    stale();
    expect(h.parking.hosts.context.parentElement).toBe(h.parking.frames.context);
    parent.connected = true; h.parking.reconcile(h.targets);
    expect(h.parking.hosts.context.parentElement).toBe(dom(parent));
    current(); stale(); h.parking.reconcile(h.targets);
    expect(h.parking.hosts.context.parentElement).toBe(h.parking.frames.context);
  });
});
