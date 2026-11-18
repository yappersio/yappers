// The screen share encode worker (T13, SS4), bundled by Vite as a separate ES module
// (`worker: { format: "es" }`). It hands every message to the encode runtime
// (`encodeRuntime.ts`), which holds all the logic; this entry only names the worker's own scope
// and, for a camera track sent to it (M5, MD-13), reads the frames here with the worker's own
// `MediaStreamTrackProcessor`.

import { createEncodeRuntime, type EncodeResponse } from "./encodeRuntime";
import type { EncodeWorkerRequest } from "./encodeClient";
import { receiveFrameSource } from "./frameChannel";

interface TrackProcessor {
  readable: ReadableStream<VideoFrame>;
}

interface EncodeWorkerScope {
  postMessage(message: EncodeResponse, transfer: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<EncodeWorkerRequest>) => void): void;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  performance: Pick<Performance, "now">;
  VideoEncoder: typeof VideoEncoder;
  VideoFrame: typeof VideoFrame;
  OffscreenCanvas?: typeof OffscreenCanvas;
  MediaStreamTrackProcessor?: new (init: { track: MediaStreamTrack }) => TrackProcessor;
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
  log: (message) => console.info(message),
});

scope.addEventListener("message", ({ data }) => {
  if (data.type === "probe") {
    scope.postMessage({ type: "probe", trackProcessor: scope.MediaStreamTrackProcessor !== undefined }, []);
    return;
  }
  if (data.type === "start" || data.type === "source") {
    if ("cameraTrack" in data) {
      const { cameraTrack, ...request } = data;
      if (scope.MediaStreamTrackProcessor === undefined) {
        scope.postMessage({ type: "error", message: "the encode worker cannot read a camera track" }, []);
        return;
      }
      const readable = new scope.MediaStreamTrackProcessor({ track: cameraTrack }).readable;
      runtime.handle({ ...request, readable });
      return;
    }
    if ("readable" in data) {
      runtime.handle(data);
      return;
    }
    const { port, ...request } = data;
    runtime.handle({ ...request, readable: receiveFrameSource(port) });
    return;
  }
  runtime.handle(data);
});
