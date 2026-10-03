import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkerProgram } from "./workerDrawRegistry";
import { createEffectsClient } from "./effectsClient";
import {
  createWorkerRuntime,
  type EffectsRequest,
  type EffectsResponse,
  type EffectsWorkerScope,
} from "./workerRuntime";

// A worker scope with a manual clock: frames run only when the test asks,
// so the test sees exactly when the runtime schedules work.

function harness() {
  let now = 0;
  const frames: Array<(time: number) => void> = [];
  const posted: EffectsResponse[] = [];
  const drawn: number[] = [];
  const scope: EffectsWorkerScope = {
    postMessage: (message) => posted.push(message),
    addEventListener: () => undefined,
    requestAnimationFrame(callback) {
      frames.push(callback);
      return frames.length;
    },
    setTimeout: () => 0,
    performance: { now: () => now, timeOrigin: 1_000 },
  };
  const program: WorkerProgram = {
    revealAt: 300,
    duration: 600,
    create: () => (_ctx, t) => drawn.push(t),
  };
  const broken: WorkerProgram = {
    revealAt: 100,
    duration: 200,
    create: () => (_ctx, t) => {
      if (t > 50) throw new Error("out of range");
    },
  };
  const runtime = createWorkerRuntime(scope, (experience, name) => {
    if (experience !== "pixel") return null;
    if (name === "space") return program;
    return name === "broken" ? broken : null;
  });
  const canvas = { width: 10, height: 10, getContext: () => ({}) } as unknown as OffscreenCanvas;
  return {
    runtime,
    posted,
    drawn,
    frames,
    canvas,
    /** Advances the clock to `ms` (worker time) and runs the frames queued so far. */
    frameAt(ms: number) {
      now = ms;
      const pending = frames.splice(0);
      for (const frame of pending) frame(ms);
    },
  };
}

describe("effects worker runtime (design-system 5.3.5)", () => {
  it("draws phase A from its start, holds the covered state, then plays phase B from the reveal", async () => {
    const h = harness();
    await h.runtime.handle({
      type: "attach",
      id: 1,
      canvas: h.canvas,
      ref: { experience: "pixel", program: "space" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: [] },
    });
    expect(h.posted).toEqual([{ type: "attached", id: 1 }]);
    expect(h.drawn).toEqual([0]);
    expect(h.frames).toHaveLength(0);

    // Shared clock: timeOrigin 1000 + now.
    await h.runtime.handle({ type: "start", canvasId: 1, startTime: 1_000 });
    h.frameAt(100);
    h.frameAt(400);
    expect(h.drawn.slice(1)).toEqual([100, 300]);
    // Holding: nothing is scheduled until the reveal message.
    expect(h.frames).toHaveLength(0);

    await h.runtime.handle({ type: "reveal", canvasId: 1, startTime: 1_900 });
    h.frameAt(1_000);
    h.frameAt(1_300);
    expect(h.drawn.slice(3)).toEqual([400, 600]);
    expect(h.posted.at(-1)).toEqual({ type: "done", canvasId: 1 });
    expect(h.frames).toHaveLength(0);
  });

  it("finishes at once and reports an unknown program", async () => {
    const h = harness();
    await h.runtime.handle({
      type: "attach",
      id: 2,
      canvas: h.canvas,
      ref: { experience: "pixel", program: "space" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: [] },
    });
    await h.runtime.handle({ type: "finish", canvasId: 2 });
    expect(h.drawn.at(-1)).toBe(600);
    expect(h.posted.at(-1)).toEqual({ type: "done", canvasId: 2 });
    await h.runtime.handle({
      type: "attach",
      id: 3,
      canvas: h.canvas,
      ref: { experience: "relay", program: "glitch" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: [] },
    });
    expect(h.posted.at(-1)).toMatchObject({ type: "error", id: 3 });
  });

  it("reports no OffscreenCanvas support without it", async () => {
    const h = harness();
    await h.runtime.handle({ type: "probe", id: 4 });
    expect(h.posted).toEqual([{ type: "probe", id: 4, supported: false }]);
  });

  it("reports a throwing program as done with an error and keeps the worker idle", async () => {
    const h = harness();
    await h.runtime.handle({
      type: "attach",
      id: 5,
      canvas: h.canvas,
      ref: { experience: "pixel", program: "broken" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: [] },
    });
    await h.runtime.handle({ type: "start", canvasId: 5, startTime: 1_000 });
    h.frameAt(60);
    expect(h.posted.at(-1)).toEqual({ type: "done", canvasId: 5, error: "out of range" });
    expect(h.frames).toHaveLength(0);
    await h.runtime.handle({ type: "finish", canvasId: 5 });
    expect(h.posted.filter((message) => message.type === "done")).toHaveLength(1);
  });

  it("closes the bitmaps a program was given, on dispose and on every failed attach", async () => {
    const h = harness();
    let closed = 0;
    const bitmaps = () =>
      [1, 2].map(() => ({ width: 1, height: 1, close: () => (closed += 1) }) as unknown as ImageBitmap);
    await h.runtime.handle({
      type: "attach",
      id: 6,
      canvas: h.canvas,
      ref: { experience: "pixel", program: "space" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: bitmaps() },
    });
    expect(closed).toBe(0);
    await h.runtime.handle({ type: "dispose", canvasId: 6 });
    expect(closed).toBe(2);
    await h.runtime.handle({
      type: "attach",
      id: 7,
      canvas: h.canvas,
      ref: { experience: "pixel", program: "missing" },
      input: { width: 10, height: 10, dpr: 1, bitmaps: bitmaps() },
    });
    expect(closed).toBe(4);
  });
});

describe("effects worker owned backings", () => {
  afterEach(() => vi.unstubAllGlobals());

  function recording(failPost = false) {
    const canvases: FakeCanvas[] = [];
    const snapshots: ImageBitmap[] = [];
    const posted: EffectsResponse[] = [];
    let finishBlob!: (blob: Blob) => void;
    let rejectBlob!: (error: Error) => void;
    let encodeEntered!: () => void;
    const encoding = new Promise<void>((resolve) => { encodeEntered = resolve; });
    class FakeCanvas {
      constructor(public width: number, public height: number) { canvases.push(this); }
      getContext() { return { drawImage: vi.fn() }; }
      transferToImageBitmap() {
        const bitmap = { width: this.width, height: this.height, close: vi.fn() } as unknown as ImageBitmap;
        snapshots.push(bitmap);
        return bitmap;
      }
      convertToBlob() {
        encodeEntered();
        return new Promise<Blob>((resolve, reject) => { finishBlob = resolve; rejectBlob = reject; });
      }
    }
    const scope: EffectsWorkerScope = {
      OffscreenCanvas: FakeCanvas as unknown as typeof OffscreenCanvas,
      performance: { now: () => 0, timeOrigin: 0 },
      setTimeout: () => 0,
      addEventListener: () => undefined,
      postMessage(message) {
        if (failPost && message.type === "bitmap") throw new Error("worker post failed");
        posted.push(message);
      },
    };
    return { runtime: createWorkerRuntime(scope, () => null), canvases, snapshots, posted, encoding,
      resolveBlob: (blob: Blob) => finishBlob(blob), rejectBlob: (error: Error) => rejectBlob(error) };
  }
  const inputBitmap = () => ({ width: 40, height: 20, close: vi.fn() }) as unknown as ImageBitmap;

  it.each([false, true])("releases every bake scratch backing and only an unposted output (post failure=%s)", async (failPost) => {
    const h = recording(failPost), input = inputBitmap();
    await h.runtime.handle({ type: "bake", id: 20, recipe: { kind: "blur", width: 40, height: 20, downscale: 2, radius: 1 }, inputs: [input] });
    expect(h.canvases).toHaveLength(4);
    expect(h.canvases.map(canvas => [canvas.width, canvas.height])).toEqual([[0, 0], [0, 0], [0, 0], [0, 0]]);
    expect(input.close).toHaveBeenCalledTimes(1);
    expect(h.snapshots[0].close).toHaveBeenCalledTimes(failPost ? 1 : 0);
    expect([h.snapshots[0].width, h.snapshots[0].height]).toEqual([40, 20]);
    expect(h.posted.at(-1)?.type).toBe(failPost ? "error" : "bitmap");
  });

  it.each([false, true])("retains encode scratch until its awaited blob settles (failure=%s)", async (fail) => {
    const h = recording(), input = inputBitmap();
    const task = h.runtime.handle({ type: "encode", id: 21, bitmap: input, quality: 0.9 });
    await h.encoding;
    expect(h.canvases[0]).toMatchObject({ width: 40, height: 20 });
    expect(input.close).not.toHaveBeenCalled();
    if (fail) h.rejectBlob(new Error("blob failed")); else h.resolveBlob(new Blob(["encoded"]));
    await task;
    expect(h.canvases[0]).toMatchObject({ width: 0, height: 0 });
    expect(input.close).toHaveBeenCalledTimes(1);
    expect(h.posted.at(-1)?.type).toBe(fail ? "error" : "blob");
  });

  it("keeps an attached backing through finish and releases it only on worker dispose, once", async () => {
    const h = harness(), input = inputBitmap();
    await h.runtime.handle({ type: "attach", id: 22, canvas: h.canvas, ref: { experience: "pixel", program: "space" }, input: { width: 10, height: 10, dpr: 1, bitmaps: [input] } });
    await h.runtime.handle({ type: "start", canvasId: 22, startTime: 1000 });
    await h.runtime.handle({ type: "finish", canvasId: 22 });
    expect([h.canvas.width, h.canvas.height]).toEqual([10, 10]);
    expect(input.close).not.toHaveBeenCalled();
    await h.runtime.handle({ type: "dispose", canvasId: 22 });
    await h.runtime.handle({ type: "dispose", canvasId: 22 });
    const count = h.drawn.length;
    h.frameAt(2000);
    expect(h.drawn).toHaveLength(count);
    expect([h.canvas.width, h.canvas.height]).toEqual([0, 0]);
    expect(input.close).toHaveBeenCalledTimes(1);
  });

  it("releases the worker-owned canvas and inputs on rejected attachment", async () => {
    const h = harness(), input = inputBitmap();
    await h.runtime.handle({ type: "attach", id: 23, canvas: h.canvas, ref: { experience: "pixel", program: "missing" }, input: { width: 10, height: 10, dpr: 1, bitmaps: [input] } });
    expect([h.canvas.width, h.canvas.height]).toEqual([0, 0]);
    expect(input.close).toHaveBeenCalledTimes(1);
    expect(h.posted.at(-1)).toMatchObject({ type: "error", id: 23 });
  });
});

describe("effects client (design-system 5.3.5)", () => {
  /** A worker that answers probes and attaches, and lets the test post anything else. */
  function fakeWorker() {
    const listeners: Record<string, Array<(event: { data?: EffectsResponse }) => void>> = {};
    const emit = (type: string, data?: EffectsResponse) => {
      for (const listener of listeners[type] ?? []) listener({ data });
    };
    const worker = {
      addEventListener(type: string, listener: (event: { data?: EffectsResponse }) => void) {
        (listeners[type] ??= []).push(listener);
      },
      postMessage(message: EffectsRequest) {
        if (message.type === "probe") queueMicrotask(() => emit("message", { type: "probe", id: message.id, supported: true }));
        if (message.type === "attach") queueMicrotask(() => emit("message", { type: "attached", id: message.id }));
      },
    };
    return { worker: worker as unknown as Worker, emit };
  }

  const canvas = { transferControlToOffscreen: () => ({}) } as unknown as HTMLCanvasElement;
  const input = { width: 10, height: 10, dpr: 1 };

  it("rejects a canvas's done when its program throws, and every canvas when the worker fails", async () => {
    const { worker, emit } = fakeWorker();
    const client = createEffectsClient(() => worker);
    const first = await client.attach(canvas, { experience: "pixel", program: "space" }, input);
    const second = await client.attach(canvas, { experience: "pixel", program: "space" }, input);
    const third = await client.attach(canvas, { experience: "pixel", program: "space" }, input);
    emit("message", { type: "done", canvasId: 2, error: "out of range" });
    await expect(first.done).rejects.toThrow("out of range");
    emit("message", { type: "done", canvasId: 3 });
    await expect(second.done).resolves.toBeUndefined();
    emit("error");
    await expect(third.done).rejects.toThrow("effects worker failed");
  });

  it("closes a bitmap that arrives for a request nobody waits for", () => {
    const { worker, emit } = fakeWorker();
    const client = createEffectsClient(() => worker);
    void client.supported();
    let closed = false;
    emit("message", { type: "bitmap", id: 99, bitmap: { close: () => (closed = true) } as unknown as ImageBitmap });
    expect(closed).toBe(true);
  });
});
