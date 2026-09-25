import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { choreograph, startTogether, type LayerAnimation } from "./choreograph";

// Fake animations: `animate()` returns a record of what WAAPI would receive,
// with the start time, pause state and current time the choreography sets.

interface FakeAnimation {
  keyframes: unknown;
  timing: KeyframeEffectOptions;
  startTime: number | null;
  currentTime: number | null;
  paused: boolean;
  finishedCalls: number;
  cancelled: boolean;
  finished: Promise<void>;
  pause(): void;
  finish(): void;
  cancel(): void;
}

let frames: Array<(time: number) => void> = [];
let timeline = 1_000;

function fakeElement(): { element: Element; animations: FakeAnimation[] } {
  const animations: FakeAnimation[] = [];
  const element = {
    animate(keyframes: unknown, timing: KeyframeEffectOptions) {
      let resolve: () => void = () => undefined;
      let reject: (error: Error) => void = () => undefined;
      const animation: FakeAnimation = {
        keyframes,
        timing,
        startTime: null,
        currentTime: null,
        paused: false,
        finishedCalls: 0,
        cancelled: false,
        finished: new Promise<void>((done, fail) => {
          resolve = done;
          reject = fail;
        }),
        pause() {
          animation.paused = true;
        },
        finish() {
          animation.finishedCalls += 1;
          resolve();
        },
        cancel() {
          animation.cancelled = true;
          reject(new Error("AbortError"));
        },
      };
      animations.push(animation);
      return animation;
    },
  } as unknown as Element;
  return { element, animations };
}

beforeEach(() => {
  frames = [];
  timeline = 1_000;
  const globals = globalThis as unknown as Record<string, unknown>;
  globals.requestAnimationFrame = (callback: (time: number) => void) => {
    frames.push(callback);
    return frames.length;
  };
  globals.cancelAnimationFrame = () => undefined;
  globals.document = {
    timeline: {
      get currentTime() {
        return timeline;
      },
    },
  };
});

afterEach(() => {
  const globals = globalThis as unknown as Record<string, unknown>;
  for (const name of ["requestAnimationFrame", "cancelAnimationFrame", "document"]) Reflect.deleteProperty(globals, name);
});

function runFrame(time: number): void {
  timeline = time;
  const pending = frames;
  frames = [];
  for (const frame of pending) frame(time);
}

function layer(element: Element, timing: KeyframeEffectOptions): LayerAnimation {
  return { element, keyframes: [{ opacity: 0 }, { opacity: 1 }], timing };
}

describe("choreograph (design-system 5.3.3 T11)", () => {
  it("creates every layer paused and starts them with one start time at the next frame", async () => {
    const a = fakeElement();
    const b = fakeElement();
    const scene = choreograph([layer(a.element, { duration: 200 }), layer(b.element, { duration: 300, delay: 100 })]);
    expect(a.animations[0].paused).toBe(true);
    expect(a.animations[0].startTime).toBeNull();
    runFrame(1_016);
    expect(await scene.ready).toBe(1_016);
    expect(a.animations[0].startTime).toBe(1_016);
    expect(b.animations[0].startTime).toBe(1_016);
    expect(scene.duration).toBe(400);
  });

  it("starts at the current time without waiting for a frame when asked", async () => {
    const a = fakeElement();
    const scene = choreograph([layer(a.element, { duration: 100 })], { startAtNextFrame: false });
    expect(await scene.ready).toBe(1_000);
    expect(frames).toHaveLength(0);
  });

  it("holds the final pose with fill forwards", () => {
    const a = fakeElement();
    choreograph([layer(a.element, { duration: 100 }), layer(a.element, { duration: 100, fill: "backwards" })], { hold: true });
    expect(a.animations.map((animation) => animation.timing.fill)).toEqual(["forwards", "both"]);
    const b = fakeElement();
    choreograph([layer(b.element, { duration: 100 })]);
    expect(b.animations[0].timing.fill).toBeUndefined();
  });

  it("passes the pseudo-element through", () => {
    const a = fakeElement();
    choreograph([{ ...layer(a.element, { duration: 100 }), pseudoElement: "::view-transition-new(root)" }]);
    expect(a.animations[0].timing.pseudoElement).toBe("::view-transition-new(root)");
  });

  it("seeks every layer on the shared timeline", () => {
    const a = fakeElement();
    const b = fakeElement();
    const scene = choreograph([layer(a.element, { duration: 200 }), layer(b.element, { duration: 400 })]);
    scene.seek(0.5);
    expect(a.animations[0].currentTime).toBe(200);
    expect(b.animations[0].currentTime).toBe(200);
  });

  it("finishes and cancels every layer", async () => {
    const a = fakeElement();
    const scene = choreograph([layer(a.element, { duration: 200 })]);
    scene.finish();
    await scene.finished;
    expect(a.animations[0].finishedCalls).toBe(1);
    const b = fakeElement();
    const cancelled = choreograph([layer(b.element, { duration: 200 })]);
    cancelled.cancel();
    await expect(cancelled.finished).rejects.toThrow();
    runFrame(1_016);
    expect(b.animations[0].startTime).toBeNull();
  });

  it("starts existing paused animations together", async () => {
    const a = fakeElement();
    const b = fakeElement();
    const animations = [a.element.animate([], {}), b.element.animate([], {})];
    const started = startTogether(animations);
    runFrame(1_032);
    expect(await started).toBe(1_032);
    expect(animations.map((animation) => animation.startTime)).toEqual([1_032, 1_032]);
  });

  it("settles ready when finished or cancelled before its first frame", async () => {
    const a = fakeElement();
    const finished = choreograph([layer(a.element, { duration: 200 })]);
    finished.finish();
    expect(await finished.ready).toBe(1_000);
    expect(a.animations[0].startTime).toBe(1_000);
    const b = fakeElement();
    const cancelled = choreograph([layer(b.element, { duration: 200 })]);
    cancelled.cancel();
    expect(await cancelled.ready).toBe(1_000);
    runFrame(1_016);
    expect(b.animations[0].startTime).toBeNull();
  });

  it("starts at once while the document is hidden, where no frames come", async () => {
    (globalThis as unknown as { document: { visibilityState?: string } }).document.visibilityState = "hidden";
    const a = fakeElement();
    const scene = choreograph([layer(a.element, { duration: 200 })]);
    expect(frames).toHaveLength(0);
    expect(await scene.ready).toBe(1_000);
    const started = startTogether([a.element.animate([], {})]);
    expect(await started).toBe(1_000);
  });
});
