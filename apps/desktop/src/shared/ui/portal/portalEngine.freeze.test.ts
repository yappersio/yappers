import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { PortalContext, PortalDirector, PortalKit, PortalRequest } from "../../theme/themePack";
import type { PortalEngineHost, PortalSettings } from "./portalEngine";

// The review freeze (development only) never settles, so it leaves the
// engine's module state (the ambient hold, the portal store) behind: every
// test loads its own copy of the modules.

type EngineModule = typeof import("./portalEngine");
type LoggerModule = typeof import("../motion/frameLogger");

const globals = globalThis as unknown as Record<string, unknown>;

let engineModule: EngineModule;
let logger: LoggerModule;

beforeEach(async () => {
  vi.resetModules();
  // The dev hooks need a window, and the frame logger a frame source that stays quiet.
  globals.window = {};
  globals.requestAnimationFrame = () => 1;
  engineModule = await import("./portalEngine");
  logger = await import("../motion/frameLogger");
});

afterEach(() => {
  for (const name of ["requestAnimationFrame", "window"]) Reflect.deleteProperty(globals, name);
});

async function drain(): Promise<void> {
  for (let turn = 0; turn < 60; turn += 1) await Promise.resolve();
}

/** A manual clock: timers fire when due, frames every 16 ms, microtasks drained in between. */
class Clock {
  t = 0;
  /** Frames requested so far. */
  requested = 0;
  private timers: Array<{ at: number; fire: () => void }> = [];
  private frames: Array<(time: number) => void> = [];

  now = () => this.t;
  delay = (ms: number) =>
    new Promise<void>((resolve) => this.timers.push({ at: this.t + Math.max(0, ms), fire: resolve }));
  frame = () => {
    this.requested += 1;
    return new Promise<number>((resolve) => this.frames.push(resolve));
  };

  async advance(ms: number): Promise<void> {
    await drain();
    const end = this.t + ms;
    while (this.t < end) {
      this.t += 1;
      const due = this.timers.filter((timer) => timer.at <= this.t);
      this.timers = this.timers.filter((timer) => timer.at > this.t);
      for (const timer of due) timer.fire();
      if (this.t % 16 === 0) {
        const frames = this.frames;
        this.frames = [];
        for (const frame of frames) frame(this.t);
      }
      await drain();
    }
  }
}

/** A minimal DOM node whose animations a test sets: its own, and its descendants' (`inner`). */
interface FakeNode {
  animations: Animation[];
  inner: Animation[];
  children: FakeNode[];
  style: Record<string, string>;
  append(child: FakeNode): void;
  remove(): void;
  getAnimations(options?: { subtree?: boolean }): Animation[];
  querySelectorAll(): FakeNode[];
}

function node(): FakeNode {
  const self: FakeNode = {
    animations: [],
    inner: [],
    children: [],
    style: {},
    append(child) {
      self.children.push(child);
    },
    remove() {},
    getAnimations: (options) => (options?.subtree === true ? [...self.animations, ...self.inner] : self.animations),
    querySelectorAll: () => [],
  };
  return self;
}

/** A paused-or-running animation stand-in that records its pose. */
function fakeAnimation(): Animation & { paused: boolean } {
  const animation = {
    paused: false,
    currentTime: null as CSSNumberish | null,
    pause() {
      animation.paused = true;
    },
    finish() {},
    cancel() {},
  };
  return animation as unknown as Animation & { paused: boolean };
}

interface Harness {
  clock: Clock;
  engine: ReturnType<EngineModule["createPortalEngine"]>;
  keep: FakeNode;
  /** Both world slots (one fake element). */
  slot: FakeNode;
  navigated: () => boolean;
  request: PortalRequest;
}

function harness(): Harness {
  const clock = new Clock();
  const root = node();
  const keep = node();
  const shield = node();
  const element = node();
  const rect = {} as DOMRect;
  let navigated = false;
  const settings: PortalSettings = { look: "sky-light", experience: "sky", portals: "full", reducedMotion: false };
  const unused: PortalDirector = {
    coverAt: 0,
    revealAt: 0,
    duration: 0,
    prepare: () => Promise.reject(new Error("unused")),
  };
  const kit = {
    spacePortal: unused,
    quickPortal: unused,
    handoff: unused,
    peerAccent: () => [],
    switchAccent: () => Promise.reject(new Error("unused")),
  } satisfies PortalKit;
  const context = (): PortalContext => ({
    root: root as unknown as HTMLElement,
    keep: keep as unknown as HTMLElement,
    world: {
      slotA: () => element as unknown as HTMLElement,
      slotB: () => element as unknown as HTMLElement,
      swap: () => undefined,
      pause: () => undefined,
      resume: () => undefined,
      bitmap: () => null,
    },
    regions: {
      nav: { parts: [], rect },
      stage: { parts: [], rect },
      context: { parts: [], rect },
      chrome: element as unknown as HTMLElement,
    },
    worker: {} as PortalContext["worker"],
    textures: {} as PortalContext["textures"],
    look: "sky-light",
    reducedMotion: false,
    viewport: { w: 1440, h: 900, dpr: 1 },
  });
  const host: PortalEngineHost = {
    now: clock.now,
    markTime: clock.now,
    frame: clock.frame,
    delay: clock.delay,
    idle: () => Promise.resolve(),
    hidden: () => false,
    onHidden: () => () => undefined,
    startTransition: (callback) => callback(),
    request: (req) => req,
    settings: () => settings,
    kit: () => Promise.resolve(kit),
    context,
    container(parent) {
      const container = node();
      (parent as unknown as FakeNode).append(container);
      return container as unknown as HTMLElement;
    },
    chrome: () => ({ shield: shield as unknown as HTMLElement, keep: keep as unknown as HTMLElement }),
    switchIdle: () => true,
    onSwitchIdle: () => () => undefined,
    report: () => undefined,
  };
  return {
    clock,
    engine: engineModule.createPortalEngine(host),
    keep,
    slot: element,
    navigated: () => navigated,
    request: {
      kind: "space",
      from: { place: { kind: "artwork", id: "istanbul" }, label: "Home" },
      to: { place: { kind: "generated", seed: "tokyo", variant: 0 }, label: "Tokyo" },
      navigate: () => {
        navigated = true;
      },
      arrivalKey: "tokyo",
    },
  };
}

/**
 * A director whose phase A is `cover` and whose reveal() runs `reveal` with
 * the preparation's container; it records how many frames the engine had
 * asked for when reveal() began.
 */
function director(
  clock: Clock,
  cover: Animation[],
  reveal: (container: FakeNode) => Promise<void>,
): PortalDirector & { framesAtReveal: number } {
  const self = {
    coverAt: 100,
    revealAt: 300,
    duration: 600,
    framesAtReveal: -1,
    async prepare(_req: PortalRequest, ctx: PortalContext) {
      const container = ctx.root as unknown as FakeNode;
      return {
        cover() {
          container.animations.push(...cover);
          return new Promise<void>(() => undefined);
        },
        async reveal() {
          self.framesAtReveal = clock.requested;
          await reveal(container);
          await new Promise<void>(() => undefined);
        },
        dispose() {},
      };
    },
  };
  return self;
}

/** Requests a freeze of the next Space portal through the development hooks. */
function installFreeze(p: number): void {
  logger.installPortalDevHooks();
  const hooks = (globals.window as Window).__HUB_PORTAL__;
  if (hooks === undefined) throw new Error("the portal dev hooks did not install");
  hooks.freeze("space", p);
}

function frozenAt(): number[] {
  const log = (globals.window as Window).__HUB_PORTAL__?.log ?? {};
  return Object.values(log)
    .flat()
    .flatMap((entry) => {
      const frozen = entry.marks.frozen;
      return typeof frozen === "number" ? [frozen] : [];
    });
}

describe("portal engine: review freeze", () => {
  it("poses phase B's animations that appear and start frames after reveal() before it marks frozen", async () => {
    const { clock, engine, navigated, request } = harness();
    const coverAnimation = fakeAnimation();
    const revealAnimations = [fakeAnimation(), fakeAnimation()];
    const staged = director(clock, [coverAnimation], async (container) => {
      // Later than two frames: a decode, then a second stage.
      for (let frame = 0; frame < 4; frame += 1) await clock.frame();
      container.animations.push(revealAnimations[0]);
      await clock.frame();
      container.animations.push(revealAnimations[1]);
      // A choreography gives its animations their start time at the next frame, which sets
      // them running again (the engine must pose them after that).
      await clock.frame();
      for (const animation of revealAnimations) animation.paused = false;
    });
    installFreeze(0.8);
    void engine.travel(request, { director: staged });
    await clock.advance(2_000);

    expect(frozenAt()).toEqual([0.8]);
    // t = 0.8 * 600 = 480: phase A at 480 ms, phase B at 480 - revealAt = 180 ms.
    expect(coverAnimation).toMatchObject({ paused: true, currentTime: 480 });
    for (const animation of revealAnimations) expect(animation).toMatchObject({ paused: true, currentTime: 180 });
    expect(navigated()).toBe(true);
  });

  it("gives up waiting for phase B after 60 frames", async () => {
    const { clock, engine, request } = harness();
    const silent = director(clock, [fakeAnimation()], () => Promise.resolve());
    installFreeze(0.8);
    void engine.travel(request, { director: silent });
    await clock.advance(3_000);

    expect(frozenAt()).toEqual([0.8]);
    expect(clock.requested - silent.framesAtReveal).toBe(engineModule.FREEZE_REVEAL_FRAMES);
  });

  it("takes phase B as complete after two quiet frames", async () => {
    const { clock, engine, request } = harness();
    const late = fakeAnimation();
    const prompt = director(clock, [fakeAnimation()], (container) => {
      container.animations.push(late);
      return Promise.resolve();
    });
    installFreeze(0.8);
    void engine.travel(request, { director: prompt });
    await clock.advance(2_000);

    expect(frozenAt()).toEqual([0.8]);
    expect(clock.requested - prompt.framesAtReveal).toBe(engineModule.FREEZE_QUIET_FRAMES);
    expect(late).toMatchObject({ paused: true, currentTime: 180 });
  });

  it("poses what reveal() starts inside a world slot and leaves the slot's older loops alone", async () => {
    const { clock, engine, slot, request } = harness();
    const loop = fakeAnimation();
    slot.inner.push(loop);
    const overlay = fakeAnimation();
    const fading = director(clock, [fakeAnimation()], () => {
      slot.inner.push(overlay);
      return Promise.resolve();
    });
    installFreeze(0.8);
    void engine.travel(request, { director: fading });
    await clock.advance(2_000);

    expect(frozenAt()).toEqual([0.8]);
    expect(overlay).toMatchObject({ paused: true, currentTime: 180 });
    expect(loop).toMatchObject({ paused: false, currentTime: null });
  });

  it("leaves the ambient loops outside the director's layers at their paused time", async () => {
    const { clock, engine, keep, request } = harness();
    const ambient = fakeAnimation();
    keep.animations.push(ambient);
    const posed = director(clock, [fakeAnimation()], () => Promise.resolve());
    installFreeze(0.3);
    void engine.travel(request, { director: posed });
    await clock.advance(2_000);

    expect(frozenAt()).toEqual([0.3]);
    expect(ambient).toMatchObject({ paused: false, currentTime: null });
  });
});
