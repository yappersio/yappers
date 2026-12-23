// The effects worker's runtime (design-system 5.3.5), kept apart from the
// worker entry so it can be tested without a worker: picture decodes (a
// catalog master cropped and resized, softened once; a stored world), bakes,
// WebP encoding and animated portal canvases. A canvas's clock comes from the director as
// shared-clock times (`performance.timeOrigin + performance.now()`): phase A
// from Commit, a hold at the covered state, phase B from the reveal message.
// The runtime draws with its own `requestAnimationFrame` only while a canvas
// is inside a running phase; holding, finished or idle, it schedules
// nothing, so the worker sleeps between messages.

import type { ExperienceId } from "../../theme/experiences";
import { runBake, type BakeRecipe, type BakeSurface } from "./bakeRecipes";
import { createBakeSurfaceScope, releaseBakeSurface } from "./bakeSurfaceScope";
import type { WorkerDrawInput, WorkerFrame, WorkerProgram } from "./workerDrawRegistry";

export interface WorkerProgramRef {
  experience: ExperienceId;
  program: string;
  params?: Readonly<Record<string, number | string | boolean>>;
}

/**
 * A picture to decode off the main thread: a URL (a catalog master) or a stored blob, the
 * part of it to keep (fractions of its size; all of it when absent), the output size in device
 * pixels, and a blur radius in output pixels baked in once (0 for none).
 */
export interface DecodeRequest {
  source: string | Blob;
  crop?: { x: number; y: number; w: number; h: number };
  width: number;
  height: number;
  soften: number;
}

export type EffectsRequest =
  | { type: "probe"; id: number }
  | ({ type: "decode"; id: number } & DecodeRequest)
  | { type: "bake"; id: number; recipe: BakeRecipe; inputs: ImageBitmap[] }
  | { type: "encode"; id: number; bitmap: ImageBitmap; quality: number }
  | {
      type: "attach";
      id: number;
      canvas: OffscreenCanvas;
      ref: WorkerProgramRef;
      input: Omit<WorkerDrawInput, "params">;
    }
  | { type: "start"; canvasId: number; startTime: number }
  | { type: "reveal"; canvasId: number; startTime: number }
  | { type: "finish"; canvasId: number }
  | { type: "dispose"; canvasId: number };

export type EffectsResponse =
  | { type: "probe"; id: number; supported: boolean }
  | { type: "bitmap"; id: number; bitmap: ImageBitmap }
  | { type: "blob"; id: number; blob: Blob }
  | { type: "attached"; id: number }
  | { type: "error"; id: number; message: string }
  /** A canvas reached its last frame, or stopped on `error` (its program threw). */
  | { type: "done"; canvasId: number; error?: string };

/** The worker global scope, addressed through a local interface (the program has the DOM library only). */
export interface EffectsWorkerScope {
  postMessage(message: EffectsResponse, transfer?: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<EffectsRequest>) => void): void;
  requestAnimationFrame?(callback: (time: number) => void): number;
  setTimeout(callback: () => void, ms: number): number;
  performance: Pick<Performance, "now" | "timeOrigin">;
  OffscreenCanvas?: typeof OffscreenCanvas;
  fetch?: typeof fetch;
  createImageBitmap?: typeof createImageBitmap;
}

interface Animated {
  /** This canvas has transferred to the worker; only its worker lifecycle releases the backing. */
  canvas: OffscreenCanvas;
  frame: WorkerFrame;
  /** The bitmaps the program was given; the worker owns them and closes them on dispose. */
  bitmaps: readonly ImageBitmap[];
  program: WorkerProgram;
  ctx: OffscreenCanvasRenderingContext2D;
  startA: number | null;
  startB: number | null;
  done: boolean;
}

/** One frame at 60 Hz, for a worker without `requestAnimationFrame`. */
const FALLBACK_FRAME_MS = 16;

export interface WorkerRuntime {
  handle(message: EffectsRequest): Promise<void>;
}

/** AVIF size from its ispe box; null for anything else. */
async function pictureSize(blob: Blob): Promise<{ w: number; h: number } | null> {
  const head = new Uint8Array(await blob.slice(0, 4096).arrayBuffer());
  for (let i = 0; i + 16 < head.length; i += 1) {
    if (head[i] === 105 && head[i + 1] === 115 && head[i + 2] === 112 && head[i + 3] === 101) {
      const view = new DataView(head.buffer, i + 8, 8);
      return { w: view.getUint32(0), h: view.getUint32(4) };
    }
  }
  return null;
}

export function createWorkerRuntime(
  scope: EffectsWorkerScope,
  lookup: (experience: ExperienceId, name: string) => WorkerProgram | null,
): WorkerRuntime {
  const canvases = new Map<number, Animated>();
  let scheduled = false;

  const sharedNow = () => scope.performance.timeOrigin + scope.performance.now();

  const supported = () => {
    const Offscreen = scope.OffscreenCanvas;
    if (Offscreen === undefined) return false;
    let probe: OffscreenCanvas | null = null;
    try {
      probe = new Offscreen(1, 1);
      return probe.getContext("2d") !== null;
    } catch {
      return false;
    } finally {
      if (probe !== null) releaseBakeSurface(probe);
    }
  };

  const surface = (width: number, height: number): BakeSurface & { canvas: OffscreenCanvas } => {
    const Offscreen = scope.OffscreenCanvas;
    if (Offscreen === undefined) throw new Error("OffscreenCanvas is not available");
    const canvas = new Offscreen(width, height);
    try {
      const ctx = canvas.getContext("2d");
      if (ctx === null) throw new Error("OffscreenCanvas 2D is not available");
      return { canvas, ctx };
    } catch (error) {
      releaseBakeSurface(canvas);
      throw error;
    }
  };

  /** The nominal time of a canvas now, or null while it has not started. */
  const timeOf = (animated: Animated, now: number): number | null => {
    if (animated.startA === null) return null;
    if (animated.startB === null) return Math.min(Math.max(0, now - animated.startA), animated.program.revealAt);
    return Math.min(animated.program.revealAt + Math.max(0, now - animated.startB), animated.program.duration);
  };

  /** True while a canvas is inside a running phase (not holding, not finished). */
  const running = (animated: Animated, now: number): boolean => {
    const t = timeOf(animated, now);
    if (t === null || animated.done) return false;
    return animated.startB === null ? t < animated.program.revealAt : t < animated.program.duration;
  };

  const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

  /**
   * Draws one frame of a canvas; a throwing program stops that canvas only
   * and reports it as done with an error, so its director can abort.
   */
  const draw = (canvasId: number, animated: Animated, t: number): boolean => {
    try {
      animated.frame(animated.ctx, t);
      return true;
    } catch (error) {
      animated.done = true;
      scope.postMessage({ type: "done", canvasId, error: errorText(error) });
      return false;
    }
  };

  const drawAll = () => {
    scheduled = false;
    const now = sharedNow();
    let again = false;
    for (const [canvasId, animated] of canvases) {
      const t = timeOf(animated, now);
      if (t === null || animated.done) continue;
      if (!draw(canvasId, animated, t)) continue;
      if (animated.startB !== null && t >= animated.program.duration) {
        animated.done = true;
        scope.postMessage({ type: "done", canvasId });
      } else if (running(animated, now)) {
        again = true;
      }
    }
    if (again) schedule();
  };

  const schedule = () => {
    if (scheduled) return;
    scheduled = true;
    if (scope.requestAnimationFrame !== undefined) scope.requestAnimationFrame(drawAll);
    else scope.setTimeout(drawAll, FALLBACK_FRAME_MS);
  };

  const fail = (id: number, error: unknown) => {
    scope.postMessage({ type: "error", id, message: errorText(error) });
  };

  const close = (bitmaps: readonly ImageBitmap[]) => {
    for (const bitmap of bitmaps) bitmap.close();
  };

  return {
    async handle(message) {
      switch (message.type) {
        case "probe":
          scope.postMessage({ type: "probe", id: message.id, supported: supported() });
          return;
        case "decode": {
          const scratch = createBakeSurfaceScope(surface);
          let decoded: ImageBitmap | null = null;
          let unposted: ImageBitmap | null = null;
          try {
            if (scope.createImageBitmap === undefined || scope.fetch === undefined) throw new Error("no decoder");
            const blob = typeof message.source === "string"
              ? await (await scope.fetch(message.source)).blob() : message.source;
            // Crop and scale while decoding: the full master never becomes a canvas source.
            const size = await pictureSize(blob);
            const crop = message.crop ?? { x: 0, y: 0, w: 1, h: 1 };
            const out = scratch.surface(message.width, message.height);
            if (size !== null) {
              const w = Math.max(1, Math.round(crop.w * size.w)), h = Math.max(1, Math.round(crop.h * size.h));
              // Decoded at twice the size and smoothed down: thin lines keep no stair-steps.
              decoded = await scope.createImageBitmap(blob, Math.round(crop.x * size.w), Math.round(crop.y * size.h), w, h, {
                resizeWidth: Math.max(message.width, Math.min(w, message.width * 2)),
                resizeHeight: Math.max(message.height, Math.min(h, message.height * 2)), resizeQuality: "high",
              });
              out.ctx.imageSmoothingEnabled = true;
              out.ctx.imageSmoothingQuality = "high";
              out.ctx.drawImage(decoded, 0, 0, message.width, message.height);
            } else {
              decoded = await scope.createImageBitmap(blob);
              out.ctx.imageSmoothingEnabled = true;
              out.ctx.imageSmoothingQuality = "high";
              out.ctx.drawImage(decoded, crop.x * decoded.width, crop.y * decoded.height,
                crop.w * decoded.width, crop.h * decoded.height, 0, 0, message.width, message.height);
            }
            decoded.close();
            decoded = null;
            const final = message.soften > 0
              ? runBake({ kind: "blur", width: message.width, height: message.height, downscale: 1,
                radius: message.soften, output: "full" }, [out.canvas], scratch.surface)
              : out;
            const bitmap = (final.canvas as OffscreenCanvas).transferToImageBitmap();
            unposted = bitmap;
            scope.postMessage({ type: "bitmap", id: message.id, bitmap }, [bitmap]);
            unposted = null;
          } catch (error) {
            unposted?.close();
            fail(message.id, error);
          } finally {
            decoded?.close();
            scratch.close();
          }
          return;
        }
        case "bake": {
          const scratch = createBakeSurfaceScope(surface);
          let unposted: ImageBitmap | null = null;
          try {
            const baked = runBake(message.recipe, message.inputs, scratch.surface).canvas as OffscreenCanvas;
            const bitmap = baked.transferToImageBitmap();
            unposted = bitmap;
            scope.postMessage({ type: "bitmap", id: message.id, bitmap }, [bitmap]);
            unposted = null;
          } catch (error) {
            unposted?.close();
            fail(message.id, error);
          } finally {
            scratch.close();
            for (const input of message.inputs) input.close();
          }
          return;
        }
        case "encode": {
          const scratch = createBakeSurfaceScope(surface);
          try {
            const target = scratch.surface(message.bitmap.width, message.bitmap.height);
            target.ctx.drawImage(message.bitmap, 0, 0);
            const blob = await target.canvas.convertToBlob({ type: "image/webp", quality: message.quality });
            scope.postMessage({ type: "blob", id: message.id, blob });
          } catch (error) {
            fail(message.id, error);
          } finally {
            scratch.close();
            message.bitmap.close();
          }
          return;
        }
        case "attach": {
          const bitmaps = message.input.bitmaps;
          try {
            const program = lookup(message.ref.experience, message.ref.program);
            const ctx = message.canvas.getContext("2d");
            if (program === null || ctx === null) {
              throw new Error(`no worker program ${message.ref.experience}/${message.ref.program}`);
            }
            const frame = program.create({ ...message.input, params: message.ref.params ?? {} });
            frame(ctx, 0);
            canvases.set(message.id, { canvas: message.canvas, frame, bitmaps, program, ctx, startA: null, startB: null, done: false });
            scope.postMessage({ type: "attached", id: message.id });
          } catch (error) {
            canvases.delete(message.id);
            close(bitmaps);
            releaseBakeSurface(message.canvas);
            fail(message.id, error);
          }
          return;
        }
        case "start": {
          const animated = canvases.get(message.canvasId);
          if (animated === undefined) return;
          animated.startA = message.startTime;
          schedule();
          return;
        }
        case "reveal": {
          const animated = canvases.get(message.canvasId);
          if (animated === undefined) return;
          if (animated.startA === null) animated.startA = message.startTime - animated.program.revealAt;
          animated.startB = message.startTime;
          schedule();
          return;
        }
        case "finish": {
          const animated = canvases.get(message.canvasId);
          if (animated === undefined || animated.done) return;
          if (!draw(message.canvasId, animated, animated.program.duration)) return;
          animated.done = true;
          scope.postMessage({ type: "done", canvasId: message.canvasId });
          return;
        }
        case "dispose": {
          const animated = canvases.get(message.canvasId);
          canvases.delete(message.canvasId);
          if (animated !== undefined) {
            close(animated.bitmaps);
            releaseBakeSurface(animated.canvas);
          }
          return;
        }
      }
    },
  };
}
