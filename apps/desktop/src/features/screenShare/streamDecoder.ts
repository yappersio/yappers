// The page's side of the decode workers (M6; design 4.11, MD-05): a host owns one worker and hands
// out one decoder per subscription, so several pictures can share a worker.
//
//   const host = createDecodeHost();                  // one worker
//   const decoder = host.create(hooks, { encoding: 1, software: true });
//   decoder.attachCanvas(stageCanvas);                // or attachOffscreen(handedBack)
//   decoder.configure(info);
//   decoder.decode(frame);                            // frame.message is transferred
//   const offscreen = await decoder.detach();         // hands the canvas back
//   decoder.close(); host.close();
//
// One shared host carries every `low` camera picture; a `main` camera and a screen each get a host
// of their own. The worker draws each decoded frame to the canvas and closes it: decoded frames
// never reach the page, so a look switch or a re-render of the stage neither stalls the video nor
// is stalled by it.
//   - `attachCanvas` moves control of a canvas element to the worker
//     (`transferControlToOffscreen`), which a canvas allows once. A stage that mounts anew takes
//     the kept element; `attachOffscreen` takes one handed back by another worker.
//   - `decode` takes the frame's buffer along (it is transferred): the frame's `message` is
//     unusable afterwards.
//   - Frames may come before `configure` or before the decoder is ready; they wait for a keyframe,
//     which the decoder asks for by `onKeyframeNeeded` (at most once a second).
//   - A worker that dies is made anew: every decoder of the old worker is attached to a fresh
//     canvas (`freshCanvas`), configured again and asked for a keyframe. One decoder's failure
//     only tells its own hooks. What the old worker had not consumed is forgotten with it.
//   - The worker's inbox is bounded by messages and bytes. Both bounds hold a whole batch of the
//     host's: the frames a late one held back come as one, and dropping any of them would cost a
//     keyframe.
//   - `close` is final; calls after it do nothing.

import { mainEncoding, type StreamInfo, type ViewerFrame } from "../../bridge/screenShareBridge";
import { FRAME_BATCH_MAX_BYTES, MAX_FRAME_BATCH_RECORDS } from "../../bridge/screenShareFrame";

import { KEYFRAME_REQUEST_INTERVAL_MS } from "./decodeRuntime";
import type { DecodeFailure, DecodeRequest, DecodeResponse } from "./decodeRuntime";

export interface StreamDecoderHooks {
  /** The decoder needs a keyframe: ask the sharer for one. */
  onKeyframeNeeded(): void;
  /**
   * How many frames wait in the decoder and how many pictures it has drawn, about twice a second
   * while it runs; `drawnTimestampUs` is the frame drawn last, `null` before the first picture.
   */
  onQueue(frames: number, drawn: number, drawnTimestampUs: number | null): void;
  /** The picture's size: sent when the first frame is drawn, and whenever it changes. */
  onSize(size: { width: number; height: number }): void;
  /** The stream cannot be played on this device. */
  onFailed(reason: DecodeFailure): void;
  /** Sustained worker-inbox pressure, independently of the native decoder queue. */
  onOverload?(): void;
  /** Frames turned back before or in the worker, and decoder or worker failures, for the stats. */
  onTrouble?(trouble: { errors: number; dropped: number }): void;
  /** A restarted worker draws to a fresh element; the host must show this one instead. */
  onCanvasReplaced?(canvas: HTMLCanvasElement): void;
}

/** What the decoder needs of a worker. */
export interface DecodeWorkerLike {
  postMessage(message: DecodeRequest, transfer?: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: MessageEvent<DecodeResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

export interface DecodeDecoderOptions {
  /** `0` main, `1` a camera's low encoding: the one this decoder plays. */
  encoding: 0 | 1;
  /** Ask the decoder for software where the platform takes it (`low` pictures). */
  software?: boolean;
  /** The element to draw to, or an offscreen handed back by another worker. */
  canvas?: HTMLCanvasElement | OffscreenCanvas;
  /** A fresh element when the worker died; without one the picture fails. */
  freshCanvas?(): HTMLCanvasElement;
}

export interface StreamDecoder {
  /** Hands the worker the element it draws to; see the module comment. */
  attachCanvas(canvas: HTMLCanvasElement): void;
  /** Hands the worker an `OffscreenCanvas` another worker gave back. */
  attachOffscreen(canvas: OffscreenCanvas): void;
  /** The stream's info, at the start and at every change. */
  configure(info: StreamInfo): void;
  /** One frame, in order; its buffer moves to the worker. */
  decode(frame: ViewerFrame): void;
  /** Hands the canvas back, transferred; `null` when the worker holds none. */
  detach(): Promise<OffscreenCanvas | null>;
  close(): void;
}

export interface DecodeHost {
  create(hooks: StreamDecoderHooks, options: DecodeDecoderOptions): StreamDecoder;
  /** Ends the worker; every decoder of it is over. */
  close(): void;
}

export function browserDecodeWorker(name = "hub-screen-decode"): DecodeWorkerLike {
  return new Worker(new URL("./decode.worker.ts", import.meta.url), {
    type: "module",
    name,
  });
}

export const MAX_DECODE_MESSAGES = MAX_FRAME_BATCH_RECORDS;
export const MAX_DECODE_BYTES = FRAME_BATCH_MAX_BYTES;
const OVERLOAD_DROPS = 8;

interface Client {
  id: number;
  hooks: StreamDecoderHooks;
  options: DecodeDecoderOptions;
  closed: boolean;
  nextId: number;
  bytes: number;
  awaitingKeyframe: boolean;
  lastRequest: number;
  dropped: number;
  pending: Map<number, number>;
  configure: Extract<DecodeRequest, { type: "configure" }> | null;
  detachWaiter: ((canvas: OffscreenCanvas | null) => void) | null;
}

export function createDecodeHost(
  createWorker: () => DecodeWorkerLike = () => browserDecodeWorker(),
): DecodeHost {
  let worker = createWorker();
  let closed = false;
  let nextDecoder = 0;
  const clients = new Map<number, Client>();

  const requestKeyframe = (client: Client) => {
    if (performance.now() - client.lastRequest < KEYFRAME_REQUEST_INTERVAL_MS) return;
    client.lastRequest = performance.now();
    client.hooks.onKeyframeNeeded();
  };

  const postConfigure = (client: Client) => {
    if (client.configure === null || client.closed) return;
    worker.postMessage(client.configure);
  };

  const handleFailure = (client: Client, reason: DecodeFailure) => {
    if (client.closed) return;
    client.hooks.onFailed(reason);
  };

  const restart = () => {
    if (closed) return;
    worker.terminate();
    worker = createWorker();
    worker.onmessage = onMessage;
    worker.onerror = onError;
    for (const client of clients.values()) {
      if (client.closed) continue;
      // The dead worker consumes nothing more: what it held must not fill the new one's inbox.
      client.pending.clear();
      client.bytes = 0;
      client.hooks.onTrouble?.({ errors: 1, dropped: 0 });
      const fresh = client.options.freshCanvas?.();
      if (fresh === undefined) {
        handleFailure(client, "decode_error");
        continue;
      }
      client.options.canvas = fresh;
      client.hooks.onCanvasReplaced?.(fresh);
      let offscreen: OffscreenCanvas;
      try {
        offscreen = fresh.transferControlToOffscreen();
      } catch {
        handleFailure(client, "decode_error");
        continue;
      }
      worker.postMessage({ type: "attach", decoder: client.id, canvas: offscreen }, [offscreen]);
      client.awaitingKeyframe = true;
      postConfigure(client);
    }
  };

  const onError = () => restart();

  const onMessage = (event: MessageEvent<DecodeResponse>) => {
    if (closed) return;
    const response = event.data;
    const client = clients.get(response.decoder);
    if (client === undefined) return;
    switch (response.type) {
      case "consumed": {
        const size = client.pending.get(response.id);
        if (size === undefined) return;
        client.pending.delete(response.id);
        client.bytes -= size;
        if (client.awaitingKeyframe) requestKeyframe(client);
        else client.dropped = 0;
        return;
      }
      case "queue":
        client.hooks.onQueue(response.frames, response.drawn, response.drawnTimestampUs);
        return;
      case "keyframe-needed":
        client.hooks.onKeyframeNeeded();
        return;
      case "trouble":
        client.hooks.onTrouble?.({ errors: response.errors, dropped: response.dropped });
        return;
      case "size":
        client.hooks.onSize({ width: response.width, height: response.height });
        return;
      case "failed":
        handleFailure(client, response.reason);
        return;
      case "detached": {
        const waiter = client.detachWaiter;
        client.detachWaiter = null;
        waiter?.(response.canvas);
      }
    }
  };

  worker.onmessage = onMessage;
  worker.onerror = onError;

  const decoderOf = (client: Client): StreamDecoder => ({
    attachCanvas(canvas) {
      if (client.closed) return;
      let offscreen: OffscreenCanvas;
      try {
        offscreen = canvas.transferControlToOffscreen();
      } catch {
        handleFailure(client, "decode_error");
        return;
      }
      client.options.canvas = canvas;
      worker.postMessage({ type: "attach", decoder: client.id, canvas: offscreen }, [offscreen]);
    },
    attachOffscreen(canvas) {
      if (client.closed) return;
      client.options.canvas = canvas;
      worker.postMessage({ type: "attach", decoder: client.id, canvas }, [canvas]);
    },
    configure(info) {
      if (client.closed) return;
      const encoding = info.encodings.find((each) => each.id === client.options.encoding) ??
        mainEncoding(info);
      const configure: Extract<DecodeRequest, { type: "configure" }> = {
        type: "configure",
        decoder: client.id,
        generation: info.generation,
        codec: encoding.codec,
        width: encoding.width,
        height: encoding.height,
        fps: encoding.fps,
        software: client.options.software === true,
      };
      // An info that changes nothing for the decoder (sound turned on, another bitrate) comes with
      // no keyframe: the picture goes on, and the worker would ignore it too.
      const before = client.configure;
      if (before !== null && before.generation === configure.generation &&
        before.codec === configure.codec && before.width === configure.width &&
        before.height === configure.height && before.fps === configure.fps) return;
      client.configure = configure;
      client.awaitingKeyframe = true;
      worker.postMessage(configure);
    },
    decode(frame) {
      if (client.closed) return;
      const full = client.bytes + frame.message.byteLength > MAX_DECODE_BYTES;
      if (client.pending.size >= MAX_DECODE_MESSAGES || full) {
        client.awaitingKeyframe = true;
        client.hooks.onTrouble?.({ errors: 0, dropped: 1 });
        if (++client.dropped === OVERLOAD_DROPS) client.hooks.onOverload?.();
        return;
      }
      if (client.awaitingKeyframe && !frame.keyframe) {
        client.hooks.onTrouble?.({ errors: 0, dropped: 1 });
        requestKeyframe(client);
        return;
      }
      client.awaitingKeyframe = false;
      const id = ++client.nextId;
      client.pending.set(id, frame.message.byteLength);
      client.bytes += frame.message.byteLength;
      worker.postMessage(
        {
          type: "frame",
          decoder: client.id,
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
    detach() {
      if (client.closed) return Promise.resolve(null);
      return new Promise((resolve) => {
        client.detachWaiter = resolve;
        worker.postMessage({ type: "detach", decoder: client.id });
      });
    },
    close() {
      if (client.closed) return;
      client.closed = true;
      client.pending.clear();
      client.bytes = 0;
      client.detachWaiter?.(null);
      client.detachWaiter = null;
      clients.delete(client.id);
      if (!closed) worker.postMessage({ type: "close-decoder", decoder: client.id });
    },
  });

  return {
    create(hooks, options) {
      if (closed) throw new Error("decode host is closed");
      const client: Client = {
        id: ++nextDecoder,
        hooks,
        options: { ...options },
        closed: false,
        nextId: 0,
        bytes: 0,
        awaitingKeyframe: false,
        lastRequest: -Infinity,
        dropped: 0,
        pending: new Map(),
        configure: null,
        detachWaiter: null,
      };
      clients.set(client.id, client);
      const decoder = decoderOf(client);
      if (options.canvas !== undefined) {
        if (typeof (options.canvas as HTMLCanvasElement).transferControlToOffscreen === "function") {
          decoder.attachCanvas(options.canvas as HTMLCanvasElement);
        } else {
          decoder.attachOffscreen(options.canvas as OffscreenCanvas);
        }
      }
      return decoder;
    },
    close() {
      if (closed) return;
      closed = true;
      for (const client of clients.values()) {
        client.closed = true;
        client.pending.clear();
        client.detachWaiter?.(null);
        client.detachWaiter = null;
      }
      clients.clear();
      worker.onmessage = null;
      worker.onerror = null;
      worker.postMessage({ type: "close" });
      worker.terminate();
    },
  };
}
