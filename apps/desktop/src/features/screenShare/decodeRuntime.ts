// The decode worker's runtime (T13, SS4; `docs/design/screen-share.md`, "Decoding and display"),
// kept apart from the worker entry so it can be tested without a worker. It decodes the frames of
// one watched stream with WebCodecs and draws each decoded frame to an `OffscreenCanvas` the stage
// handed over, closing it at once: decoded frames never leave the worker.
//
//   - It is configured from the stream's info, and again whenever the info changes the codec or
//     the size; until the decoder is ready, and after any trouble, it waits for a keyframe and asks
//     for one (at most once a second).
//   - At most `MAX_DECODE_QUEUE` frames wait in the decoder. A delta frame that finds it fuller
//     waits for the next keyframe; a keyframe that finds it fuller starts the decoder over.
//   - A gap in the sequence (a frame that never came) breaks the chain: the frames after it wait
//     for a keyframe. The sequence jumps where the sharer skipped frames on purpose, but only ever
//     up to a keyframe, so a gap before a delta frame is a real loss.
//   - A decoder that fails is made anew and waits for a keyframe; three failures in ten seconds
//     end the stream as not playable.
//   - The queue size is reported every half second while a decoder runs.
//   - A decoded picture is shown on the sharer's clock, a short adaptive moment (40-120 ms, see
//     `playoutDelay.ts`) after it could be, so uneven arrivals play evenly. At most
//     `MAX_HELD_PICTURES` wait; past that the oldest shows at once.

import { createPlayoutDelay } from "./playoutDelay";
import { decoderConfig, type Size } from "./screenSharePresets";
import type { ScreenShareCodec } from "../../bridge/screenShareFrame";

export interface DecodeConfigure {
  /** The share's number: a new share is a new stream, whose sequence starts again. */
  generation: string;
  codec: ScreenShareCodec;
  width: number;
  height: number;
  fps: number;
}

export interface DecodeFrame {
  keyframe: boolean;
  /** The wire sequence of the frame. */
  sequence: number;
  timestampUs: number;
  /** The frame message, and where the encoded frame starts in it. */
  message: ArrayBuffer;
  payloadOffset: number;
}

export type DecodeRequest =
  /** The canvas frames are drawn to; a new one replaces the old and takes over its picture. */
  | { type: "attach"; canvas: OffscreenCanvas }
  | ({ type: "configure" } & DecodeConfigure)
  | ({ type: "frame"; id: number } & DecodeFrame)
  | { type: "close" };

export type DecodeFailure = "unsupported" | "decode_error";

export type DecodeResponse =
  | { type: "consumed"; id: number }
  /** How many frames wait in the decoder. */
  | { type: "queue"; frames: number }
  | { type: "keyframe-needed" }
  /** The size of the picture: sent with the first frame drawn, and whenever it changes. */
  | { type: "size"; width: number; height: number }
  /** The stream cannot be played; the runtime decodes no more until it is configured again. */
  | { type: "failed"; reason: DecodeFailure };

/** What the runtime needs of its worker scope, so a test can stand in for it. */
export interface DecodeScope {
  postMessage(message: DecodeResponse): void;
  VideoDecoder: (new (init: VideoDecoderInit) => VideoDecoder) & {
    isConfigSupported(config: VideoDecoderConfig): Promise<VideoDecoderSupport>;
  };
  EncodedVideoChunk: new (init: EncodedVideoChunkInit) => EncodedVideoChunk;
  setInterval(callback: () => void, ms: number): number;
  clearInterval(timer: number): void;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  /** A clock in milliseconds. */
  now(): number;
}

export interface DecodeRuntime {
  handle(request: DecodeRequest): void;
}

/** The most frames that may wait in the decoder. */
export const MAX_DECODE_QUEUE = 3;
/** The least time between two requests for a keyframe. */
export const KEYFRAME_REQUEST_INTERVAL_MS = 1_000;
/** How often the queue size is reported. */
export const QUEUE_REPORT_INTERVAL_MS = 500;
/** How many decoder failures within `FAILURE_WINDOW_MS` end the stream as not playable. */
export const MAX_DECODER_FAILURES = 3;
export const FAILURE_WINDOW_MS = 10_000;
/** The most decoded pictures that wait for their moment to show. */
export const MAX_HELD_PICTURES = 6;

export function createDecodeRuntime(scope: DecodeScope): DecodeRuntime {
  let canvas: OffscreenCanvas | null = null;
  let context: OffscreenCanvasRenderingContext2D | null = null;
  let drawn: Size | null = null;
  let stream: DecodeConfigure | null = null;
  let config: VideoDecoderConfig | null = null;
  let decoder: VideoDecoder | null = null;
  /** Counts the configurations, so that an answer for an old one is not used. */
  let epoch = 0;
  let awaitingKeyframe = true;
  let lastSequence: number | null = null;
  let lastKeyframeRequest: number | null = null;
  let failures: number[] = [];
  let failed = false;
  let queueTimer: number | null = null;
  const playout = createPlayoutDelay();
  /** Decoded pictures waiting for their moment, oldest first, and the timer of the first. */
  let held: VideoFrame[] = [];
  let showTimer: number | null = null;

  const requestKeyframe = () => {
    const now = scope.now();
    if (lastKeyframeRequest !== null && now - lastKeyframeRequest < KEYFRAME_REQUEST_INTERVAL_MS) {
      return;
    }
    lastKeyframeRequest = now;
    scope.postMessage({ type: "keyframe-needed" });
  };

  const draw = (frame: VideoFrame) => {
    try {
      if (canvas === null || context === null) return;
      const width = frame.displayWidth;
      const height = frame.displayHeight;
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
      }
      context.drawImage(frame, 0, 0);
      if (drawn === null || drawn.width !== width || drawn.height !== height) {
        drawn = { width, height };
        scope.postMessage({ type: "size", width, height });
      }
    } finally {
      frame.close();
    }
  };

  /** Shows every held picture that is due, then waits for the next. */
  const showDue = () => {
    showTimer = null;
    while (held.length > 0) {
      const next = held[0]!;
      const wait = held.length > MAX_HELD_PICTURES ? 0 : playout.wait(next.timestamp, scope.now());
      if (wait > 0) {
        showTimer = scope.setTimeout(showDue, wait);
        return;
      }
      held.shift();
      draw(next);
    }
  };

  const present = (frame: VideoFrame) => {
    held.push(frame);
    if (showTimer === null) showDue();
  };

  const dropHeld = () => {
    if (showTimer !== null) scope.clearTimeout(showTimer);
    showTimer = null;
    for (const frame of held) frame.close();
    held = [];
    playout.reset();
  };

  const stopQueueReports = () => {
    if (queueTimer !== null) scope.clearInterval(queueTimer);
    queueTimer = null;
  };

  const closeDecoder = () => {
    stopQueueReports();
    dropHeld();
    if (decoder !== null && decoder.state !== "closed") decoder.close();
    decoder = null;
  };

  const fail = (reason: DecodeFailure) => {
    failed = true;
    closeDecoder();
    scope.postMessage({ type: "failed", reason });
  };

  const openDecoder = () => {
    if (config === null) return;
    closeDecoder();
    awaitingKeyframe = true;
    lastSequence = null;
    try {
      decoder = new scope.VideoDecoder({ output: present, error: onDecoderError });
      decoder.configure(config);
    } catch {
      fail("unsupported");
      return;
    }
    queueTimer = scope.setInterval(() => {
      scope.postMessage({ type: "queue", frames: decoder?.decodeQueueSize ?? 0 });
    }, QUEUE_REPORT_INTERVAL_MS);
    requestKeyframe();
  };

  function onDecoderError() {
    if (failed) return;
    const now = scope.now();
    failures = [...failures.filter((at) => now - at < FAILURE_WINDOW_MS), now];
    if (failures.length >= MAX_DECODER_FAILURES) {
      fail("decode_error");
      return;
    }
    openDecoder();
  }

  const configure = (next: DecodeConfigure) => {
    if (
      stream !== null &&
      stream.generation === next.generation &&
      stream.codec === next.codec &&
      stream.width === next.width &&
      stream.height === next.height &&
      stream.fps === next.fps
    ) {
      return;
    }
    epoch += 1;
    stream = next;
    failed = false;
    failures = [];
    lastKeyframeRequest = null;
    closeDecoder();
    awaitingKeyframe = true;
    lastSequence = null;
    config = decoderConfig(next.codec, { width: next.width, height: next.height }, next.fps);
    if (config === null) {
      fail("unsupported");
      return;
    }
    const mine = epoch;
    const wanted = config;
    scope.VideoDecoder.isConfigSupported(wanted).then(
      (support) => {
        if (mine !== epoch) return;
        if (support.supported === true) openDecoder();
        else fail("unsupported");
      },
      () => {
        if (mine === epoch) fail("unsupported");
      },
    );
  };

  const decode = (frame: DecodeFrame) => {
    if (failed) return;
    if (decoder === null || decoder.state !== "configured") {
      requestKeyframe();
      return;
    }
    if (lastSequence !== null && frame.sequence <= lastSequence) return;
    if (!frame.keyframe && lastSequence !== null && frame.sequence !== lastSequence + 1) {
      awaitingKeyframe = true;
    }
    if (awaitingKeyframe && !frame.keyframe) {
      requestKeyframe();
      return;
    }
    if (decoder.decodeQueueSize > MAX_DECODE_QUEUE) {
      if (!frame.keyframe) {
        awaitingKeyframe = true;
        requestKeyframe();
        return;
      }
      // Behind at a keyframe: start over from it rather than wait for the queue.
      if (config !== null) {
        decoder.reset();
        decoder.configure(config);
        dropHeld();
      }
    }
    try {
      decoder.decode(
        new scope.EncodedVideoChunk({
          type: frame.keyframe ? "key" : "delta",
          timestamp: frame.timestampUs,
          data: new Uint8Array(frame.message, frame.payloadOffset),
        }),
      );
    } catch {
      onDecoderError();
      return;
    }
    playout.arrived(frame.timestampUs, scope.now());
    awaitingKeyframe = false;
    lastSequence = frame.sequence;
  };

  const attach = (next: OffscreenCanvas) => {
    const nextContext = next.getContext("2d", { alpha: false, desynchronized: true });
    if (nextContext === null) return;
    // The stage got a new canvas: it keeps the picture the old one showed.
    if (canvas !== null && drawn !== null) {
      next.width = canvas.width;
      next.height = canvas.height;
      nextContext.drawImage(canvas, 0, 0);
    }
    canvas = next;
    context = nextContext;
  };

  const close = () => {
    epoch += 1;
    closeDecoder();
    stream = null;
    config = null;
    canvas = null;
    context = null;
    drawn = null;
  };

  return {
    handle(request) {
      switch (request.type) {
        case "attach":
          attach(request.canvas);
          return;
        case "configure":
          configure(request);
          return;
        case "frame":
          try { decode(request); }
          finally { scope.postMessage({ type: "consumed", id: request.id }); }
          return;
        case "close":
          close();
      }
    },
  };
}
