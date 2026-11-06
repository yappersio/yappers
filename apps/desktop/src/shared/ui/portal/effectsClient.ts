// The main thread's client of the effects worker (design-system 5.3.5). The
// worker starts on the first request, never at startup, and ends after
// `WORKER_IDLE_MS` with no request in flight and no canvas attached (the next
// request starts it again; it holds nothing between requests). Every request
// carries an id and settles exactly once. Where the worker or OffscreenCanvas
// is missing (design-system 5.6), bakes and encodes run on the main thread
// (callers already run them at idle) and `attach` rejects, so a director
// drawn in the worker falls back to the crossfade director.

import type { EffectsWorker } from "../../theme/themePack";
import { runBake, type BakeRecipe, type BakeSurface } from "./bakeRecipes";
import { createBakeSurfaceScope, releaseBakeSurface } from "./bakeSurfaceScope";
import type { DecodeRequest, EffectsRequest, EffectsResponse, WorkerProgramRef } from "./workerRuntime";

declare module "../../theme/themePack" {
  interface EffectsWorker {
    /** True when the worker runs with OffscreenCanvas 2D. */
    supported(): Promise<boolean>;
    /**
     * Decodes, crops, resizes and softens a picture in the worker, so no frame of the main thread
     * pays for a full-size decode (0.0.1 test #54); rejects where the worker is missing, and the
     * caller decodes itself.
     */
    decode(request: DecodeRequest): Promise<ImageBitmap>;
    /** Bakes a recipe; the inputs are transferred (consumed): pass clones, never cached bitmaps. */
    bake(recipe: BakeRecipe, inputs: ImageBitmap[]): Promise<ImageBitmap>;
    /** Encodes a bitmap as WebP (consumed) for the persistent art cache. */
    encode(bitmap: ImageBitmap, quality?: number): Promise<Blob>;
    /** Moves a canvas's drawing into the worker, running a registered program. */
    attach(canvas: HTMLCanvasElement, ref: WorkerProgramRef, input: WorkerCanvasInput): Promise<WorkerCanvas>;
  }
}

export type { DecodeRequest, WorkerProgramRef };

export interface WorkerCanvasInput {
  width: number;
  height: number;
  dpr: number;
  /** Transferred to the worker. */
  bitmaps?: ImageBitmap[];
}

/**
 * A portal canvas drawn in the worker. Times are document timeline times
 * (a frame's `requestAnimationFrame` time); the client converts them to the
 * shared clock.
 */
export interface WorkerCanvas {
  /** Phase A from `startTime`, holding at the covered state. */
  start(startTime: number): void;
  /** Phase B from `startTime`, the one the engine chose. */
  reveal(startTime: number): void;
  /** Jumps to the last frame (window hidden). */
  finish(): void;
  dispose(): void;
  /**
   * Resolves at the last frame of phase B (or on dispose); rejects when the
   * program throws or the worker fails, so the director aborts (5.3.2).
   */
  readonly done: Promise<void>;
}

/** WebP quality of the persistent art cache. */
const WEBP_QUALITY = 0.9;
/** How long an idle worker stays before it is ended (ms). */
export const WORKER_IDLE_MS = 30_000;

type Pending = { resolve(response: EffectsResponse): void; reject(error: Error): void };
type DoneWaiter = { resolve(): void; reject(error: Error): void };

export function createEffectsClient(createWorker: () => Worker | null): EffectsWorker {
  let worker: Worker | null | undefined;
  let nextId = 1;
  let probe: Promise<boolean> | null = null;
  const pending = new Map<number, Pending>();
  const done = new Map<number, DoneWaiter>();
  /** Attached canvases not yet disposed: the worker draws them, so it stays. */
  const canvases = new Set<number>();
  let idle = 0;

  const rest = () => {
    clearTimeout(idle);
    if (!worker || pending.size > 0 || canvases.size > 0) return;
    idle = setTimeout(() => {
      if (!worker || pending.size > 0 || canvases.size > 0) return;
      worker.terminate();
      worker = undefined;
    }, WORKER_IDLE_MS);
  };

  const settleDone = (canvasId: number, error: Error | null) => {
    const waiter = done.get(canvasId);
    done.delete(canvasId);
    if (waiter === undefined) return;
    if (error === null) waiter.resolve();
    else waiter.reject(error);
  };

  const connect = (): Worker | null => {
    clearTimeout(idle);
    if (worker !== undefined) return worker;
    try {
      worker = createWorker();
    } catch {
      worker = null;
    }
    worker?.addEventListener("message", (event: MessageEvent<EffectsResponse>) => {
      const message = event.data;
      if (message.type === "done") {
        settleDone(message.canvasId, message.error === undefined ? null : new Error(message.error));
        return;
      }
      const request = pending.get(message.id);
      if (request === undefined) {
        // A late answer nobody waits for: its bitmap is ours to close.
        if (message.type === "bitmap") message.bitmap.close();
        return;
      }
      pending.delete(message.id);
      if (message.type === "error") request.reject(new Error(message.message));
      else request.resolve(message);
      rest();
    });
    // An uncaught error in the worker does not end it, so requests keep
    // their answers; every animated canvas is treated as failed.
    worker?.addEventListener("error", () => {
      for (const canvasId of [...done.keys()]) settleDone(canvasId, new Error("effects worker failed"));
    });
    return worker;
  };

  const send = (
    build: (id: number) => EffectsRequest,
    transfer: Transferable[] = [],
    unposted?: () => void,
  ): Promise<EffectsResponse> => {
    const target = connect();
    if (target === null) {
      unposted?.();
      return Promise.reject(new Error("no effects worker"));
    }
    const id = nextId++;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      try {
        target.postMessage(build(id), transfer);
      } catch (error) {
        pending.delete(id);
        rest();
        // A synchronous send failure did not transfer ownership. Async worker errors must not
        // run this cleanup: the worker already owns the transferred inputs in that case.
        unposted?.();
        reject(error);
      }
    });
  };

  const post = (message: EffectsRequest) => connect()?.postMessage(message);

  const supported = (): Promise<boolean> => {
    probe ??= send((id) => ({ type: "probe", id })).then(
      (response) => response.type === "probe" && response.supported,
      () => false,
    );
    return probe;
  };

  return {
    supported,
    async decode(request) {
      if (!(await supported())) throw new Error("no effects worker");
      const response = await send((id) => ({ type: "decode", id, ...request }));
      if (response.type !== "bitmap") throw new Error("decode: unexpected response");
      return response.bitmap;
    },
    async bake(recipe, inputs) {
      if (!(await supported())) return bakeOnMainThread(recipe, inputs);
      const response = await send((id) => ({ type: "bake", id, recipe, inputs }), inputs, () => {
        for (const input of inputs) input.close();
      });
      if (response.type !== "bitmap") throw new Error("bake: unexpected response");
      return response.bitmap;
    },
    async encode(bitmap, quality = WEBP_QUALITY) {
      if (!(await supported())) return encodeOnMainThread(bitmap, quality);
      const response = await send((id) => ({ type: "encode", id, bitmap, quality }), [bitmap], () => bitmap.close());
      if (response.type !== "blob") throw new Error("encode: unexpected response");
      return response.blob;
    },
    async attach(canvas, ref, input) {
      if (!(await supported())) throw new Error("no OffscreenCanvas in the effects worker");
      const offscreen = canvas.transferControlToOffscreen();
      const bitmaps = input.bitmaps ?? [];
      const response = await send(
        (id) => ({
          type: "attach",
          id,
          canvas: offscreen,
          ref,
          input: { width: input.width, height: input.height, dpr: input.dpr, bitmaps },
        }),
        [offscreen, ...bitmaps],
        () => {
          for (const bitmap of bitmaps) bitmap.close();
          // Only the unposted OffscreenCanvas is still ours; never resize the transferred DOM host.
          releaseBakeSurface(offscreen);
        },
      );
      const canvasId = response.type === "attached" ? response.id : 0;
      canvases.add(canvasId);
      const finished = new Promise<void>((resolve, reject) => done.set(canvasId, { resolve, reject }));
      finished.catch(() => undefined);
      const shared = (time: number) => performance.timeOrigin + time;
      return {
        start: (startTime) => post({ type: "start", canvasId, startTime: shared(startTime) }),
        reveal: (startTime) => post({ type: "reveal", canvasId, startTime: shared(startTime) }),
        finish: () => post({ type: "finish", canvasId }),
        dispose: () => {
          settleDone(canvasId, null);
          if (!canvases.delete(canvasId)) return;
          post({ type: "dispose", canvasId });
          rest();
        },
        done: finished,
      };
    },
  };
}

function domSurface(width: number, height: number): BakeSurface & { canvas: HTMLCanvasElement } {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  try {
    const ctx = canvas.getContext("2d");
    if (ctx === null) throw new Error("no 2D canvas");
    return { canvas, ctx };
  } catch (error) {
    releaseBakeSurface(canvas);
    throw error;
  }
}

/** The main-thread fallback of a bake (callers run it at idle). */
async function bakeOnMainThread(recipe: BakeRecipe, inputs: ImageBitmap[]): Promise<ImageBitmap> {
  const scratch = createBakeSurfaceScope(domSurface);
  try {
    return await createImageBitmap(runBake(recipe, inputs, scratch.surface).canvas);
  } finally {
    scratch.close();
    for (const input of inputs) input.close();
  }
}

async function encodeOnMainThread(bitmap: ImageBitmap, quality: number): Promise<Blob> {
  const scratch = createBakeSurfaceScope(domSurface);
  try {
    const { canvas, ctx } = scratch.surface(bitmap.width, bitmap.height);
    ctx.drawImage(bitmap, 0, 0);
    return await new Promise((resolve, reject) => {
      canvas.toBlob((blob) => (blob === null ? reject(new Error("encode failed")) : resolve(blob)), "image/webp", quality);
    });
  } finally {
    scratch.close();
    bitmap.close();
  }
}

function browserWorker(): Worker | null {
  if (typeof Worker === "undefined") return null;
  return new Worker(new URL("./effects.worker.ts", import.meta.url), { type: "module", name: "hub-effects" });
}

/** The app's one effects worker client. */
export const effects: EffectsWorker = createEffectsClient(browserWorker);

/** Bakes a recipe in the effects worker; the inputs are consumed (pass clones of cached bitmaps). */
export function bake(recipe: BakeRecipe, inputs: ImageBitmap[]): Promise<ImageBitmap> {
  return effects.bake(recipe, inputs);
}
