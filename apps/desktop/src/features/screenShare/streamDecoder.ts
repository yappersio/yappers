// The stream decoder (T13, SS4; `docs/design/screen-share.md`, "Decoding and display"): the page's
// side of the decode worker, one per watched stream, for the viewer's stage (SS5) to use.
//
//   const decoder = createStreamDecoder({
//     onKeyframeNeeded: () => void watch?.requestKeyframe(),
//     onQueue: (frames) => watch?.reportDecoderQueue(frames),
//     onSize: (size) => showPicture(size),        // the first frame is drawn; the size changed
//     onFailed: (reason) => showCannotPlay(reason),
//   });
//   decoder.attachCanvas(stageCanvas);
//   const watch = await watchScreenShare(sharer, capabilities.decoders, {
//     onInfo: (info) => decoder.configure(info),
//     onFrame: (frame) => decoder.decode(frame),
//     onNotice: ...,
//     onEnded: (reason) => decoder.close(),
//   });
//
// The worker draws each decoded frame to the canvas and closes it: decoded frames never reach the
// page, so a look switch or a re-render of the stage neither stalls the video nor is stalled by it.
//   - `attachCanvas` moves control of a canvas element to the worker
//     (`transferControlToOffscreen`), which a canvas allows once. A stage that mounts anew brings
//     a new canvas element and attaches it: the worker keeps the last picture on it.
//   - `decode` takes the frame's buffer along (it is transferred): the frame's `message` is
//     unusable afterwards.
//   - Frames may come before `configure` or before the decoder is ready; they wait for a keyframe,
//     which the decoder asks for by `onKeyframeNeeded` (at most once a second).
//   - `close` is final; calls after it do nothing.

import { mainEncoding, type StreamInfo, type ViewerFrame } from "../../bridge/screenShareBridge";

import { KEYFRAME_REQUEST_INTERVAL_MS } from "./decodeRuntime";
import type { DecodeFailure, DecodeRequest, DecodeResponse } from "./decodeRuntime";

export interface StreamDecoderHooks {
  /** The decoder needs a keyframe: ask the sharer for one. */
  onKeyframeNeeded(): void;
  /** How many frames wait in the decoder, about twice a second while it runs. */
  onQueue(frames: number): void;
  /** The picture's size: sent when the first frame is drawn, and whenever it changes. */
  onSize(size: { width: number; height: number }): void;
  /** The stream cannot be played on this device. */
  onFailed(reason: DecodeFailure): void;
  /** Sustained worker-inbox pressure, independently of the native decoder queue. */
  onOverload?(): void;
}

/** What the decoder needs of a worker. */
export interface DecodeWorkerLike {
  postMessage(message: DecodeRequest, transfer?: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: MessageEvent<DecodeResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

export interface StreamDecoder {
  /** Hands the worker the canvas it draws to; see the module comment. */
  attachCanvas(canvas: HTMLCanvasElement): void;
  /** The stream's info, at the start and at every change. */
  configure(info: StreamInfo): void;
  /** One frame, in order; its buffer moves to the worker. */
  decode(frame: ViewerFrame): void;
  close(): void;
}

export function browserDecodeWorker(): DecodeWorkerLike {
  return new Worker(new URL("./decode.worker.ts", import.meta.url), {
    type: "module",
    name: "hub-screen-decode",
  });
}

export const MAX_DECODE_MESSAGES = 4;
export const MAX_DECODE_BYTES = 2 * 1024 * 1024;
const OVERLOAD_DROPS = 8;

export function createStreamDecoder(
  hooks: StreamDecoderHooks,
  createWorker: () => DecodeWorkerLike = browserDecodeWorker,
): StreamDecoder {
  const worker = createWorker();
  let closed = false;
  let nextId = 0;
  let bytes = 0;
  let awaitingKeyframe = false;
  let lastRequest = -Infinity;
  let dropped = 0;
  const pending = new Map<number, number>();
  const requestKeyframe = () => {
    if (performance.now() - lastRequest < KEYFRAME_REQUEST_INTERVAL_MS) return;
    lastRequest = performance.now();
    hooks.onKeyframeNeeded();
  };
  worker.onmessage = (event) => {
    if (closed) return;
    const response = event.data;
    switch (response.type) {
      case "consumed": {
        const size = pending.get(response.id);
        if (size === undefined) return;
        pending.delete(response.id);
        bytes -= size;
        if (awaitingKeyframe) requestKeyframe();
        else dropped = 0;
        return;
      }
      case "queue":
        hooks.onQueue(response.frames);
        return;
      case "keyframe-needed":
        hooks.onKeyframeNeeded();
        return;
      case "size":
        hooks.onSize({ width: response.width, height: response.height });
        return;
      case "failed":
        hooks.onFailed(response.reason);
    }
  };
  // A worker that dies leaves the stream not playable.
  worker.onerror = () => {
    if (!closed) hooks.onFailed("decode_error");
  };
  return {
    attachCanvas(canvas) {
      if (closed) return;
      const offscreen = canvas.transferControlToOffscreen();
      worker.postMessage({ type: "attach", canvas: offscreen }, [offscreen]);
    },
    configure(info) {
      if (closed) return;
      const main = mainEncoding(info);
      worker.postMessage({
        type: "configure",
        generation: info.generation,
        codec: main.codec,
        width: main.width,
        height: main.height,
        fps: main.fps,
      });
    },
    decode(frame) {
      if (closed) return;
      const full = bytes + frame.message.byteLength > MAX_DECODE_BYTES;
      if (pending.size >= MAX_DECODE_MESSAGES || full) {
        awaitingKeyframe = true;
        if (++dropped === OVERLOAD_DROPS) hooks.onOverload?.();
        return;
      }
      if (awaitingKeyframe && !frame.keyframe) { requestKeyframe(); return; }
      awaitingKeyframe = false;
      const id = ++nextId;
      pending.set(id, frame.message.byteLength);
      bytes += frame.message.byteLength;
      worker.postMessage(
        {
          type: "frame",
          id,
          keyframe: frame.keyframe,
          sequence: frame.sequence,
          timestampUs: frame.timestampUs,
          message: frame.message,
          payloadOffset: frame.payloadOffset,
        },
        [frame.message],
      );
    },
    close() {
      if (closed) return;
      closed = true;
      pending.clear();
      bytes = 0;
      worker.onmessage = null;
      worker.onerror = null;
      worker.postMessage({ type: "close" });
      worker.terminate();
    },
  };
}
