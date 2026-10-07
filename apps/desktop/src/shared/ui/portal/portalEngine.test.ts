import { afterEach, describe, expect, it } from "vitest";

import { registerAmbientLoop } from "../motion/ambientPolicy";
import type { PortalContext, PortalDirector, PortalKit, PortalRequest } from "../../theme/themePack";
import {
  ARRIVAL_LIMIT_MS,
  PHASE_OVERRUN_MS,
  PREPARE_WAIT_MS,
  createPortalEngine,
  type PortalEngineHost,
  type PortalSettings,
} from "./portalEngine";
import { portalStore } from "./portalStore";

// A manual clock: time advances one millisecond per step, timers fire when
// due and frames every 16 ms, with the microtask queue drained in between,
// so the engine's awaits interleave the way they do in a browser. Like a
// real browser, it delivers no frames while the window is hidden.

async function drain(): Promise<void> {
  for (let turn = 0; turn < 60; turn += 1) await Promise.resolve();
}

class Clock {
  t = 0;
  hidden = false;
  private timers: Array<{ at: number; fire: () => void }> = [];
  private frames: Array<(time: number) => void> = [];

  now = () => this.t;
  delay = (ms: number) =>
    new Promise<void>((resolve) => this.timers.push({ at: this.t + Math.max(0, ms), fire: resolve }));
  frame = () => new Promise<number>((resolve) => this.frames.push(resolve));

  async advance(ms: number): Promise<void> {
    await drain();
    const end = this.t + ms;
    while (this.t < end) {
      this.t += 1;
      const due = this.timers.filter((timer) => timer.at <= this.t);
      this.timers = this.timers.filter((timer) => timer.at > this.t);
      for (const timer of due) timer.fire();
      if (this.t % 16 === 0 && !this.hidden) {
        const frames = this.frames;
        this.frames = [];
        for (const frame of frames) frame(this.t);
      }
      await drain();
    }
  }
}

type LogEntry = [string, number];

/** A minimal DOM node: style, children, layer queries and removal. */
interface FakeNode {
  name: string;
  style: Record<string, string>;
  attributes: Record<string, string>;
  children: FakeNode[];
  removed: boolean;
  append(child: FakeNode): void;
  remove(): void;
  getAnimations(): Animation[];
  querySelectorAll(selector: string): FakeNode[];
  animate(): unknown;
}

function node(name: string, attributes: Record<string, string> = {}): FakeNode {
  const self: FakeNode = {
    name,
    style: {},
    attributes,
    children: [],
    removed: false,
    append(child) {
      self.children.push(child);
    },
    remove() {
      self.removed = true;
    },
    getAnimations: () => [],
    querySelectorAll: () => {
      const found: FakeNode[] = [];
      const walk = (parent: FakeNode) => {
        for (const child of parent.children) {
          if ("data-portal-layer" in child.attributes) found.push(child);
          walk(child);
        }
      };
      walk(self);
      return found;
    },
    animate: () => ({ pause() {}, finished: Promise.resolve(), cancel() {}, finish() {} }),
  };
  return self;
}

interface DirectorOptions {
  throwOn?: "cover";
  prepareMs?: number;
  disposeThrows?: boolean;
  revealHangs?: boolean;
  timing?: { coverAt: number; revealAt: number; duration: number };
}

/** A director whose phases take their nominal times on the manual clock; it builds one layer. */
function fakeDirector(clock: Clock, log: LogEntry[], name: string, options: DirectorOptions = {}): PortalDirector {
  const timing = options.timing ?? { coverAt: 100, revealAt: 300, duration: 600 };
  return {
    ...timing,
    async prepare(_req, ctx) {
      const layer = node(name, { "data-portal-layer": "" });
      (ctx.root as unknown as FakeNode).append(layer);
      log.push([`${name}:prepare`, clock.t]);
      if (options.prepareMs !== undefined) await clock.delay(options.prepareMs);
      return {
        async cover() {
          log.push([`${name}:cover`, clock.t]);
          if (options.throwOn === "cover") throw new Error("director failed");
          const start = await clock.frame();
          log.push([`${name}:coverStart`, start]);
          await clock.delay(timing.coverAt - (clock.t - start));
          log.push([`${name}:covered`, clock.t]);
        },
        async reveal() {
          log.push([`${name}:reveal`, clock.t]);
          if (options.revealHangs === true) await new Promise(() => undefined);
          await clock.frame();
          await clock.delay(timing.duration - timing.revealAt);
          log.push([`${name}:revealed`, clock.t]);
        },
        dispose() {
          log.push([`${name}:dispose`, clock.t]);
          if (options.disposeThrows === true) throw new Error("dispose failed");
        },
      };
    },
  };
}

interface Harness {
  host: PortalEngineHost;
  clock: Clock;
  log: LogEntry[];
  engine: ReturnType<typeof createPortalEngine>;
  errors: unknown[];
  settings: PortalSettings;
  shield: FakeNode;
  root: FakeNode;
  swaps(): number;
  hide(): void;
  resize(): void;
  geometry: { stageWidth: number };
  layer(name: string): FakeNode | undefined;
}

interface HarnessOptions {
  full?: DirectorOptions;
  quick?: DirectorOptions;
  kitDelay?: number;
}

/** Every clock of the running test, advanced after it so no portal (and its ambient hold) outlives it. */
const clocks: Clock[] = [];

function harness(options: HarnessOptions = {}): Harness {
  const clock = new Clock();
  clocks.push(clock);
  const log: LogEntry[] = [];
  const errors: unknown[] = [];
  let hiddenListener: (() => void) | null = null;
  let viewportListener: (() => void) | null = null;
  const geometry = { stageWidth:1287 };
  let swaps = 0;
  const settings: PortalSettings = { look: "sky-light", experience: "sky", portals: "full", reducedMotion: false };
  const kit = {
    spacePortal: fakeDirector(clock, log, "full", options.full),
    quickPortal: fakeDirector(clock, log, "quick", options.quick),
    handoff: fakeDirector(clock, log, "handoff"),
    peerAccent: () => [],
    switchAccent: () => Promise.reject(new Error("unused")),
  } satisfies PortalKit;
  const root = node("root");
  const shield = node("shield");
  const element = node("element");
  let front = node("world-front");
  let back = node("world-back");
  const rect = {} as DOMRect;
  const world: PortalContext["world"] = {
      slotA: () => front as unknown as HTMLElement,
      slotB: () => back as unknown as HTMLElement,
      swap: () => {
        swaps += 1;
        [front, back] = [back, front];
        log.push(["world:swap", clock.t]);
      },
      clearSpare: (retired) => {
        expect(retired).toBe(back);
        expect(retired).not.toBe(front);
        log.push(["world:clearSpare", clock.t]);
      },
      pause: () => undefined,
      resume: () => undefined,
      bitmap: () => null,
    };
  const stageRect = (): DOMRect => ({x:466,y:124,width:geometry.stageWidth,height:898,left:466,top:124,right:466+geometry.stageWidth,bottom:1022,toJSON:() => ({})});
  const context = (): PortalContext => ({
    root: root as unknown as HTMLElement,
    world,
    regions: {
      nav: { parts: [], rect },
      stage: { parts: [], rect: settings.experience === "horizon" ? stageRect() : rect },
      context: { parts: [], rect },
      chrome: element as unknown as HTMLElement,
    },
    worker: {} as PortalContext["worker"],
    textures: {} as PortalContext["textures"],
    look: settings.look,
    reducedMotion: false,
    viewport: { w: 1440, h: 900, dpr: 1 },
  });
  const host: PortalEngineHost = {
    now: clock.now,
    markTime: clock.now,
    frame: clock.frame,
    delay: clock.delay,
    idle: () => Promise.resolve(),
    hidden: () => clock.hidden,
    onHidden(listener) {
      hiddenListener = listener;
      return () => {
        hiddenListener = null;
      };
    },
    onViewportChange(listener) { viewportListener=listener; return () => { viewportListener=null; }; },
    startTransition: (callback) => callback(),
    request: (req) => req,
    settings: () => settings,
    kit: () =>
      options.kitDelay === undefined ? Promise.resolve(kit) : clock.delay(options.kitDelay).then(() => kit),
    context,
    container(parent) {
      const container = node("preparation");
      (parent as unknown as FakeNode).append(container);
      return container as unknown as HTMLElement;
    },
    chrome: () => ({ shield: shield as unknown as HTMLElement }),
    switchIdle: () => true,
    onSwitchIdle: () => () => undefined,
    report: (error) => errors.push(error),
  };
  return {
    host,
    clock,
    log,
    engine: createPortalEngine(host),
    errors,
    settings,
    shield,
    root,
    swaps: () => swaps,
    geometry,
    resize() { viewportListener?.(); },
    hide() {
      clock.hidden = true;
      hiddenListener?.();
    },
    layer: (name) => root.querySelectorAll("").find((layer) => layer.name === name),
  };
}

function request(log: LogEntry[], clock: Clock, arrivalKey: string, kind: PortalRequest["kind"] = "space"): PortalRequest {
  return {
    kind,
    from: { place: { kind: "catalog", id: "city-istanbul" }, label: "Home" },
    to: { place: { kind: "generated", seed: arrivalKey, variant: 0 }, label: arrivalKey },
    navigate: () => log.push([`navigate:${arrivalKey}`, clock.t]),
    arrivalKey,
  };
}

function at(log: LogEntry[], name: string): number | undefined {
  return log.find(([entry]) => entry === name)?.[1];
}

const globals = globalThis as unknown as Record<string, unknown>;

/** The abort fade runs `choreograph`, which needs a frame source and a timeline. */
function installAnimationGlobals(): void {
  globals.requestAnimationFrame = (callback: (time: number) => void) => {
    queueMicrotask(() => callback(0));
    return 1;
  };
  globals.cancelAnimationFrame = () => undefined;
  globals.document = { timeline: { currentTime: 0 }, visibilityState: "visible" };
}

afterEach(async () => {
  for (const clock of clocks.splice(0)) {
    clock.hidden = false;
    await clock.advance(3_000);
  }
  for (const name of ["requestAnimationFrame", "cancelAnimationFrame", "document"]) Reflect.deleteProperty(globals, name);
});

describe("portal engine: two phases", () => {
  it("navigates once at coverAt and reveals at revealAt on phase A's clock", async () => {
    const { clock, log, engine, shield } = harness();
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    await clock.advance(200);
    engine.arrive("tokyo");
    await clock.advance(800);

    const phaseAStart = 16;
    expect(at(log, "full:covered")).toBe(phaseAStart + 100);
    expect(at(log, "navigate:tokyo")).toBe(phaseAStart + 100);
    expect(log.filter(([entry]) => entry.startsWith("navigate")).length).toBe(1);
    expect(at(log, "full:reveal")).toBe(phaseAStart + 300);
    expect(at(log, "full:dispose")).toBeGreaterThanOrEqual(at(log, "full:revealed") ?? Infinity);
    expect(settled).toBe(true);
    expect(portalStore.getState().phase).toBe("idle");
    expect(shield.style.visibility).toBe("hidden");
  });

  it("exposes the phase to script only", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(50);
    expect(portalStore.getState().phase).toBe("cover");
    await clock.advance(150);
    expect(portalStore.getState().phase).toBe("hold");
    await clock.advance(1_500);
    expect(portalStore.getState().phase).toBe("idle");
  });

  it("shows and promotes the chosen preparation's layers at Commit, then removes them", async () => {
    const { clock, log, engine, root } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(20);
    const layer = root.querySelectorAll("")[0];
    expect(layer.style).toMatchObject({ visibility: "visible", willChange: "transform, opacity" });
    engine.arrive("tokyo");
    await clock.advance(1_000);
    expect(layer.style).toMatchObject({ visibility: "hidden", willChange: "" });
    expect(root.children.every((container) => container.removed)).toBe(true);
  });
});

describe("portal engine: arrival", () => {
  it("holds the cover for a late arrival and reveals when it comes", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(616);
    expect(at(log, "full:reveal")).toBeUndefined();
    engine.arrive("tokyo");
    await clock.advance(1);
    expect(at(log, "full:reveal")).toBe(616);
    expect(at(log, "navigate:tokyo")).toBeLessThan(616);
  });

  it("reveals anyway 700 ms after revealAt without an arrival", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(1_500);
    expect(at(log, "full:reveal")).toBe(16 + 300 + ARRIVAL_LIMIT_MS);
  });

  it("ignores an arrival for another destination", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(200);
    engine.arrive("istanbul");
    await clock.advance(1_000);
    expect(at(log, "full:reveal")).toBe(16 + 300 + ARRIVAL_LIMIT_MS);
  });
});

describe("portal engine: preparation", () => {
  it("keeps a late Prepare's layers hidden, drops them at once and commits quick within 150 ms", async () => {
    const { clock, log, engine, layer } = harness({ full: { prepareMs: 400 } });
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(PREPARE_WAIT_MS + 20);
    expect(at(log, "quick:cover")).toBeLessThanOrEqual(PREPARE_WAIT_MS);
    const full = layer("full");
    expect(full?.style.visibility).toBeUndefined();
    expect(full?.style.willChange).toBeUndefined();
    expect(layer("quick")?.style.visibility).toBe("visible");
    await clock.advance(400);
    expect(at(log, "full:dispose")).toBeDefined();
  });

  it("plays a prepared portal with its real director's timing, even while its kit loads", async () => {
    const { clock, log, engine } = harness({ kitDelay: 30 });
    engine.prepare(request(log, clock, "tokyo"));
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(140);
    engine.arrive("tokyo");
    await clock.advance(400);
    const coverStart = at(log, "full:coverStart") ?? Number.NaN;
    expect(at(log, "full:reveal")).toBe(coverStart + 300);
    expect(log.filter(([entry]) => entry === "full:prepare")).toHaveLength(1);
  });
});

describe("portal engine: interruptions", () => {
  it("queues a later request, keeps only the newest, and plays it quick after Settle", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(50);
    let droppedSettled = false;
    void engine.travel(request(log, clock, "field-lab")).then(() => {
      droppedSettled = true;
    });
    void engine.travel(request(log, clock, "night-shift"));
    await clock.advance(1);
    expect(droppedSettled).toBe(true);
    expect(portalStore.getState().queued).toBe(true);
    engine.arrive("tokyo");
    await clock.advance(800);
    engine.arrive("night-shift");
    await clock.advance(1_200);

    expect(at(log, "navigate:field-lab")).toBeUndefined();
    const firstDone = at(log, "full:dispose") ?? Infinity;
    expect(at(log, "quick:cover")).toBeGreaterThanOrEqual(firstDone);
    expect(at(log, "navigate:night-shift")).toBeDefined();
  });

  it("drops a request for the destination already travelling", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(20);
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(2_000);
    expect(log.filter(([entry]) => entry === "navigate:tokyo")).toHaveLength(1);
  });

  it("plays quick within 2.5 s of the last Settle", async () => {
    const { clock, log, engine } = harness();
    void engine.travel(request(log, clock, "tokyo"));
    engine.arrive("tokyo");
    await clock.advance(1_000);
    void engine.travel(request(log, clock, "istanbul"));
    await clock.advance(10);
    expect(at(log, "quick:cover")).toBeDefined();
  });

  it("settles while hidden when the window hides during the hold", async () => {
    const { clock, log, engine, hide, shield } = harness();
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    await clock.advance(150);
    hide();
    await clock.advance(5);
    expect(at(log, "full:reveal")).toBe(150);
    expect(settled).toBe(true);
    expect(portalStore.getState().phase).toBe("idle");
    expect(shield.style.visibility).toBe("hidden");
  });

  it("navigates and settles when the window hides before the first frame", async () => {
    const { clock, log, engine, hide } = harness();
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    await clock.advance(5);
    hide();
    await clock.advance(5);
    expect(at(log, "navigate:tokyo")).toBe(5);
    expect(settled).toBe(true);
  });

  it("switches instantly while the window is hidden", async () => {
    const { clock, log, engine, hide } = harness();
    hide();
    void engine.travel(request(log, clock, "tokyo"));
    await clock.advance(1);
    expect(at(log, "navigate:tokyo")).toBe(0);
    expect(at(log, "full:cover")).toBeUndefined();
  });
});

describe("portal engine: failures", () => {
  it("cleans up fully when a director's dispose() throws", async () => {
    const { clock, log, engine, shield, errors } = harness({ full: { disposeThrows: true } });
    let paused = false;
    const unregister = registerAmbientLoop({
      setPaused: (next) => {
        paused = next;
      },
    });
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    await clock.advance(100);
    expect(paused).toBe(true);
    engine.arrive("tokyo");
    await clock.advance(2_000);
    unregister();
    expect(settled).toBe(true);
    expect(errors).toHaveLength(1);
    expect(shield.style.visibility).toBe("hidden");
    expect(paused).toBe(false);
    expect(portalStore.getState().phase).toBe("idle");
  });

  it("aborts a throwing director to a fade and still navigates", async () => {
    installAnimationGlobals();
    const { clock, log, engine, errors, shield } = harness({ full: { throwOn: "cover" } });
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    await clock.advance(20);
    expect(errors).toHaveLength(1);
    expect(at(log, "navigate:tokyo")).toBe(16);
    expect(settled).toBe(true);
    expect(shield.style.visibility).toBe("hidden");
  });

  it("aborts a director whose phase never ends (a hung worker)", async () => {
    installAnimationGlobals();
    const { clock, log, engine, errors, shield } = harness({ full: { revealHangs: true } });
    let settled = false;
    void engine.travel(request(log, clock, "tokyo")).then(() => {
      settled = true;
    });
    engine.arrive("tokyo");
    await clock.advance(16 + 300 + 300 + PHASE_OVERRUN_MS + 20);
    expect(errors).toHaveLength(1);
    expect(settled).toBe(true);
    expect(shield.style.visibility).toBe("hidden");
  });
});

describe("portal engine: the world", () => {
  it.each([false, true])("releases the exact retired spare after director disposal (dispose throws: %s)", async (disposeThrows) => {
    const { engine, clock, log } = harness({ full: { disposeThrows } });
    void engine.travel(request(log, clock, "spare"));
    engine.arrive("spare");
    await clock.advance(1_000);
    const index = (name: string) => log.findIndex(([entry]) => entry === name);
    expect(index("world:swap")).toBeGreaterThan(-1);
    expect(index("full:dispose")).toBeGreaterThan(index("world:swap"));
    expect(index("world:clearSpare")).toBeGreaterThan(index("full:dispose"));
    expect(log.filter(([entry]) => entry === "world:clearSpare")).toHaveLength(1);
  });

  it("swaps the world slots after a Space portal, never after a peer portal", async () => {
    const space = harness();
    void space.engine.travel(request(space.log, space.clock, "tokyo"));
    space.engine.arrive("tokyo");
    await space.clock.advance(1_000);
    expect(space.swaps()).toBe(1);

    const peer = harness();
    const peerLike = fakeDirector(peer.clock, peer.log, "peer", {
      timing: { coverAt: 120, revealAt: 200, duration: 520 },
    });
    void peer.engine.travel(request(peer.log, peer.clock, "dm-1", "peer"), { director: peerLike });
    peer.engine.arrive("dm-1");
    await peer.clock.advance(1_000);
    expect(at(peer.log, "navigate:dm-1")).toBeDefined();
    expect(peer.swaps()).toBe(0);
  });
});

describe("Horizon sampled cohort invalidation", () => {
  it("rejects a warm preparation after Members changes region geometry at the same viewport", async () => {
    const h=harness(); h.settings.experience="horizon"; h.settings.look="horizon-dark";
    h.engine.prepare(request(h.log,h.clock,"tokyo")); await h.clock.advance(20);
    h.geometry.stageWidth=985;
    h.engine.prepare(request(h.log,h.clock,"tokyo")); await h.clock.advance(20);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
    const finished = h.engine.travel(request(h.log,h.clock,"tokyo"));
    h.engine.arrive("tokyo");
    await h.clock.advance(800); await finished;
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
    expect(h.log.filter(([event]) => event === "full:cover")).toHaveLength(1);
    expect(h.log.filter(([event]) => event === "navigate:tokyo")).toHaveLength(1);
    expect(h.swaps()).toBe(1);
  });
  it("retains a warm preparation when Horizon region geometry and world handle still match", async () => {
    const h=harness(); h.settings.experience="horizon"; h.settings.look="horizon-dark";
    h.engine.prepare(request(h.log,h.clock,"tokyo")); await h.clock.advance(20);
    void h.engine.travel(request(h.log,h.clock,"tokyo")); await h.clock.advance(800);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(1);
  });
  it("settles Horizon through its existing hurry cleanup on viewport change, and releases the listener", async () => {
    const h=harness(); h.settings.experience="horizon"; h.settings.look="horizon-dark";
    void h.engine.travel(request(h.log,h.clock,"tokyo")); await h.clock.advance(50);
    h.resize(); await h.clock.advance(5);
    expect(portalStore.getState().phase).toBe("idle"); expect(h.shield.style.visibility).toBe("hidden");
    expect(h.log.filter(([event]) => event === "navigate:tokyo")).toHaveLength(1); expect(h.swaps()).toBe(1);
    const count=h.log.length; h.resize(); await h.clock.advance(5); expect(h.swaps()).toBe(1); expect(h.log.length).toBe(count);
  });
  it("does not alter another pack's in-flight timing or listen for its viewport change", async () => {
    const h=harness(); void h.engine.travel(request(h.log,h.clock,"tokyo")); await h.clock.advance(50);
    h.resize(); await h.clock.advance(5); expect(portalStore.getState().phase).toBe("cover");
    expect(at(h.log,"navigate:tokyo")).toBeUndefined(); await h.clock.advance(800);
  });
});

describe("unused preparation ownership", () => {
  it("retains the same-look warm preparation while its root and chrome still match", async () => {
    const h = harness();
    h.engine.prepare(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(20);
    h.engine.prepare(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(20);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(1);
    void h.engine.travel(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(800);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(1);
  });

  it("drops an unused slot immediately and disposes a late preparation exactly once", async () => {
    const h = harness({ full: { prepareMs: 150 } });
    h.engine.prepare(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(20);
    h.engine.discardPrepared();
    h.engine.discardPrepared();
    expect(h.root.children.every((child) => child.removed)).toBe(true);
    await h.clock.advance(200);
    expect(h.log.filter(([event]) => event === "full:dispose")).toHaveLength(1);
    void h.engine.travel(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(1000);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
  });

  it("does not refill an old-host preparation while a look switch is active", async () => {
    const h = harness();
    h.host.switchIdle = () => false;
    h.engine.prepare(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(20);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(0);
    expect(h.root.children).toHaveLength(0);
  });

  for (const owner of ["root", "chrome"] as const) {
    it(`replaces an unused same-look preparation after its ${owner} changes`, async () => {
      const h = harness();
      h.engine.prepare(request(h.log, h.clock, "tokyo"));
      await h.clock.advance(20);
      const original = h.host.context;
      const replacement = node("replacement") as unknown as HTMLElement;
      h.host.context = (settings) => {
        const ctx = original(settings)!;
        return owner === "root" ? { ...ctx, root: replacement } :
          { ...ctx, regions: { ...ctx.regions, chrome: replacement } };
      };
      h.engine.prepare(request(h.log, h.clock, "tokyo"));
      await h.clock.advance(20);
      expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
      expect(h.log.filter(([event]) => event === "full:dispose")).toHaveLength(1);
      void h.engine.travel(request(h.log, h.clock, "tokyo"));
      await h.clock.advance(800);
      expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
    });
  }

  it("rejects a cached old chrome at consumption without requiring a new pointer intent", async () => {
    const h = harness();
    h.engine.prepare(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(20);
    const original = h.host.context;
    const replacement = node("replacement") as unknown as HTMLElement;
    h.host.context = (settings) => {
      const ctx = original(settings)!;
      return { ...ctx, regions: { ...ctx.regions, chrome: replacement } };
    };
    void h.engine.travel(request(h.log, h.clock, "tokyo"));
    await h.clock.advance(1600);
    expect(h.log.filter(([event]) => event === "full:prepare")).toHaveLength(2);
    expect(h.log.filter(([event]) => event === "full:dispose")).toHaveLength(2);
  });
});
