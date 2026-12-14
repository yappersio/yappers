import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { switchStatusStore } from "../../shared/theme/experienceSwitch";
import { portalStore } from "../../shared/ui/portal/portalStore";
import { ContextDockController } from "./contextDockMotion";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const looks = ["night", "horizon", "relay", "pixel", "lens", "terminal", "sky"];

class Handle {
  playState = "running";
  reverse = vi.fn();
  finish!: () => void;
  finished = new Promise<void>((resolve) => { this.finish = resolve; });
  cancel = vi.fn(() => { this.playState = "idle"; this.finish(); });
}

let reduced = false;
let controllers: ContextDockController[] = [];
let observers: { deliver: () => void; observe: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }[];
function fixture(mode = "docked", easing = "linear") {
  const root = {
    dataset: {} as Record<string, string>, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    animate: vi.fn(), getBoundingClientRect: vi.fn(),
  };
  const region = { offsetLeft: 807, offsetTop: 124, offsetWidth: 290, offsetHeight: 700 };
  const children = [{ animate: vi.fn() }, { animate: vi.fn() }];
  const node = {
    parentElement: region, children, closest: () => root, contains: () => false, querySelector: () => null,
    getBoundingClientRect: vi.fn(), animate: vi.fn((_frames: Keyframe[], _options: KeyframeAnimationOptions) => new Handle()),
  };
  const stage = { animate: vi.fn(), getBoundingClientRect: vi.fn() };
  Object.assign(root, { querySelector: () => stage });
  const controller = new ContextDockController();
  controllers.push(controller);
  const update = (mode: string, shown: boolean, reduced = false) =>
    controller.update(root as unknown as HTMLElement, mode, shown, reduced);
  const show = (open: boolean) => controller.onDockLayout(node as unknown as HTMLElement, open);
  vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: (name: string) =>
    name === "--hub-ease-standard" ? easing : name === "--hub-motion-utility" ? ".26s" : "180ms" }));
  update(mode, false);
  return { controller, root, region, node, stage, show, update };
}

beforeEach(() => {
  reduced = false;
  observers = [];
  portalStore.setState({ phase: "idle" });
  switchStatusStore.setState({ phase: "idle" });
  vi.stubGlobal("HTMLElement", class {});
  vi.stubGlobal("document", { documentElement: { dataset: {} }, activeElement: null });
  vi.stubGlobal("window", { addEventListener: vi.fn(), removeEventListener: vi.fn(),
    matchMedia: () => ({ matches: reduced }) });
  vi.stubGlobal("ResizeObserver", class {
    observe = vi.fn();
    disconnect = vi.fn();
    constructor(readonly deliver: () => void) { observers.push(this); }
  });
  vi.stubGlobal("requestAnimationFrame", vi.fn());
});
afterEach(() => {
  controllers.forEach((controller) => controller.dispose());
  controllers = [];
  portalStore.setState({ phase: "idle" });
  switchStatusStore.setState({ phase: "idle" });
  vi.unstubAllGlobals();
});

describe("one dock owner", () => {
  it.each(looks)("keeps %s stage and drawer contents at layout size on repeated page switches", async (look) => {
    const css = readFileSync(new URL(`../../styles/tokens/experiences/${look}.css`, import.meta.url), "utf8");
    const easing = /--hub-ease-standard:\s*(cubic-bezier\([^)]+\))/.exec(css)![1];
    const [, y1, , y2] = easing.slice(13, -1).split(",").map(Number);
    for (const value of [y1, y2]) { expect(value).toBeGreaterThanOrEqual(0); expect(value).toBeLessThanOrEqual(1); }
    const f = fixture("none", easing);
    for (let n = 0; n < 12; n++) {
      f.controller.mode = "docked";
      f.show(true);
      f.show(true);
      expect(f.root.dataset.contextMotion).toBe("busy");
      const [frames, options] = f.node.animate.mock.calls.at(-1)!;
      expect(options).toMatchObject({ duration: 260, easing });
      expect(frames).toEqual([{ transform: "translateX(100%)", opacity: 0 }, { transform: "translateX(0%)", opacity: 1 }]);
      const entry = f.node.animate.mock.results.at(-1)!.value as Handle;
      entry.finish();
      await entry.finished;
      expect(entry.cancel).toHaveBeenCalledOnce();
      expect(f.root.dataset.contextMotion).toBeUndefined();
      f.controller.mode = "none";
      f.show(false);
      const exit = f.node.animate.mock.results.at(-1)!.value as Handle;
      expect(f.controller.ownedExit()).toEqual([exit]);
      exit.finish();
      await exit.finished;
      expect(exit.cancel).not.toHaveBeenCalled();
      f.controller.attachDock(null);
      expect(exit.cancel).toHaveBeenCalledOnce();
    }
    expect(f.node.animate).toHaveBeenCalledTimes(24);
    expect(f.root.animate).not.toHaveBeenCalled();
    expect(f.stage.animate).not.toHaveBeenCalled();
    for (const child of f.node.children) expect(child.animate).not.toHaveBeenCalled();
    expect(requestAnimationFrame).not.toHaveBeenCalled();
    expect(f.stage.getBoundingClientRect).not.toHaveBeenCalled();
    expect(f.node.getBoundingClientRect).not.toHaveBeenCalled();
  });

  it("refreshes a moved dock after layout without a synchronous read during a look switch", () => {
    const f = fixture();
    f.show(true);
    const width = vi.fn(() => 290);
    Object.defineProperty(f.region, "offsetWidth", { get: width });
    switchStatusStore.setState({ phase: "animating" });
    f.controller.appearanceChanged();
    f.show(true);
    f.region.offsetLeft = 600;
    switchStatusStore.setState({ phase: "idle" });
    expect(width).not.toHaveBeenCalled();
    expect(observers[0].observe).toHaveBeenLastCalledWith(f.region);
    observers[0].deliver();
    expect(f.controller.exitStyle()?.left).toBe(600);
  });

  it("reverses a single active handle and ignores stale completions", async () => {
    const f = fixture();
    f.show(true);
    const animation = f.node.animate.mock.results[0].value as Handle;
    f.show(false);
    expect(f.controller.ownedExit()).toEqual([animation]);
    f.show(true);
    expect(f.node.animate).toHaveBeenCalledOnce();
    expect(animation.reverse).toHaveBeenCalledTimes(2);
    expect(f.controller.ownedExit()).toEqual([]);
    animation.finish();
    await animation.finished;
    expect(animation.cancel).toHaveBeenCalledOnce();
    expect(f.root.dataset.contextMotion).toBeUndefined();
  });

  it("uses logical exit bounds, without an observer feedback loop or a transformed rect", () => {
    const f = fixture();
    f.show(true);
    f.region.offsetWidth = 360;
    observers[0].deliver();
    expect(f.controller.exitStyle()).toMatchObject({ left: 807, top: 124, width: 360, height: 700 });
    f.show(false);
    f.region.offsetWidth = 0;
    observers[0].deliver();
    expect(f.controller.exitStyle()?.width).toBe(360);
    expect(observers[0].observe).toHaveBeenCalledOnce();
    f.controller.dispose();
    expect(observers[0].disconnect).toHaveBeenCalledOnce();
  });

  it("releases before look, portal and overlay changes, including a pending exit", () => {
    for (const interrupt of ["look", "portal", "overlay", "resize"]) {
      const f = fixture();
      f.show(true);
      const animation = f.node.animate.mock.results[0].value as Handle;
      if (interrupt === "look") switchStatusStore.setState({ phase: "preparing" } as never);
      if (interrupt === "portal") portalStore.setState({ phase: "cover" });
      if (interrupt === "overlay") f.update("overlay", false);
      if (interrupt === "resize") {
        const callback = vi.mocked(window.addEventListener).mock.calls.filter(([name]) => name === "resize").at(-1)?.[1];
        if (typeof callback === "function") callback(new Event("resize"));
      }
      expect(animation.cancel).toHaveBeenCalledOnce();
      expect(f.root.dataset.contextMotion).toBeUndefined();
      f.controller.dispose();
      switchStatusStore.setState({ phase: "idle" });
      portalStore.setState({ phase: "idle" });
    }
  });

  it("takes the final layout for either reduced motion setting", () => {
    const f = fixture();
    reduced = true;
    f.show(true);
    reduced = false;
    f.update("docked", false, true);
    f.show(false);
    expect(f.node.animate).not.toHaveBeenCalled();
    expect(f.controller.ownedExit()).toEqual([]);
  });
});
