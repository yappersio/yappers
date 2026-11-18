// The decode worker (M6; design 4.11, MD-05), bundled by Vite as a separate ES module
// (`worker: { format: "es" }`). One worker hosts several decoders: every `low` camera picture
// shares one, while a `main` camera and a screen each get a worker of their own. It hands every
// message to the decode runtime (`decodeRuntime.ts`), which holds all the logic; this entry only
// names the worker's own scope.

import { createDecodeRuntime, type DecodeRequest, type DecodeResponse } from "./decodeRuntime";

interface DecodeWorkerScope {
  postMessage(message: DecodeResponse, transfer?: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<DecodeRequest>) => void): void;
  setInterval(callback: () => void, ms: number): number;
  clearInterval(timer: number): void;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  performance: Pick<Performance, "now">;
  VideoDecoder: typeof VideoDecoder;
  EncodedVideoChunk: typeof EncodedVideoChunk;
}

const scope = self as unknown as DecodeWorkerScope;

const runtime = createDecodeRuntime({
  postMessage: (message, transfer) => scope.postMessage(message, transfer),
  VideoDecoder: scope.VideoDecoder,
  EncodedVideoChunk: scope.EncodedVideoChunk,
  setInterval: (callback, ms) => scope.setInterval(callback, ms),
  clearInterval: (timer) => scope.clearInterval(timer),
  setTimeout: (callback, ms) => scope.setTimeout(callback, ms),
  clearTimeout: (timer) => scope.clearTimeout(timer),
  now: () => scope.performance.now(),
});

scope.addEventListener("message", (event) => runtime.handle(event.data));
