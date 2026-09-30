// The screen share encode worker (T13, SS4), bundled by Vite as a separate ES module
// (`worker: { format: "es" }`). It hands every message to the encode runtime
// (`encodeRuntime.ts`), which holds all the logic; this entry only names the worker's own scope.

import { createEncodeRuntime, type EncodeRequest, type EncodeResponse } from "./encodeRuntime";

interface EncodeWorkerScope {
  postMessage(message: EncodeResponse, transfer: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<EncodeRequest>) => void): void;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  performance: Pick<Performance, "now">;
  VideoEncoder: typeof VideoEncoder;
  VideoFrame: typeof VideoFrame;
  OffscreenCanvas?: typeof OffscreenCanvas;
}

const scope = self as unknown as EncodeWorkerScope;

const runtime = createEncodeRuntime({
  postMessage: (message, transfer) => scope.postMessage(message, transfer ?? []),
  VideoEncoder: scope.VideoEncoder,
  VideoFrame: scope.VideoFrame,
  OffscreenCanvas: scope.OffscreenCanvas,
  setTimeout: (callback, ms) => scope.setTimeout(callback, ms),
  clearTimeout: (timer) => scope.clearTimeout(timer),
  now: () => scope.performance.now(),
});

scope.addEventListener("message", (event) => runtime.handle(event.data));
