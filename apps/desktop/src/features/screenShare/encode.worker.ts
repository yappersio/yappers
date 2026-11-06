// The screen share encode worker (T13, SS4), bundled by Vite as a separate ES module
// (`worker: { format: "es" }`). It hands every message to the encode runtime
// (`encodeRuntime.ts`), which holds all the logic; this entry only names the worker's own scope.

import { createEncodeRuntime, type EncodeResponse } from "./encodeRuntime";
import type { EncodeWorkerRequest } from "./encodeClient";
import { receiveFrameSource } from "./frameChannel";

interface EncodeWorkerScope {
  postMessage(message: EncodeResponse, transfer: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<EncodeWorkerRequest>) => void): void;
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

scope.addEventListener("message", ({ data }) => {
  if (data.type === "start" || data.type === "source") {
    if ("readable" in data) runtime.handle(data);
    else {
      const { port, ...request } = data;
      runtime.handle({ ...request, readable: receiveFrameSource(port) });
    }
  } else runtime.handle(data);
});
