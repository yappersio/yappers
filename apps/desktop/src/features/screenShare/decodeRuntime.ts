// The decode worker's runtime (M6; design 4.11, MD-05), kept apart from the worker entry so it can
// be tested without a worker. One runtime hosts several decoders -- one per subscription -- each
// with its own canvas, queue, playout delay, keyframe pacing and failure window. The worker itself
// is shared by every `low` camera picture; a `main` camera and a screen each get their own.
//
//   - A decoder is configured from its stream's info, and again whenever the info changes the codec
//     or the size; until it is ready, and after any trouble, it waits for a keyframe and asks for
//     one (at most once a second, per decoder).
//   - At most `MAX_DECODE_QUEUE` frames wait in a decoder. A delta frame that finds it fuller waits
//     for the next keyframe; a keyframe that finds it fuller starts the decoder over.
//   - A gap in the sequence (a frame that never came) breaks the chain: the frames after it wait
//     for a keyframe. The sequence jumps where the sharer skipped frames on purpose, but only ever
//     up to a keyframe, so a gap before a delta frame is a real loss.
//   - A decoder that fails is made anew and waits for a keyframe; three failures in ten seconds
//     end that stream as not playable. Other decoders in the runtime are untouched.
//   - The queue, the drawn count and the last drawn moment are reported every half second while a
//     decoder runs, which the page turns into received/decoded fps and freeze time.
//   - A decoded picture is shown on the sharer's clock, a short adaptive moment (40-120 ms, see
//     `playoutDelay.ts`) after it could be, so uneven arrivals play evenly. At most
//     `MAX_HELD_PICTURES` wait; past that the oldest shows at once.
//   - `detach` hands a canvas back to the page (transferred), so it can be moved to another worker
//     when a tile changes between `low` and `main`. `attach` takes the canvas of a new decoder.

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
  /** Ask for software decoding (a `low` camera picture), so hardware stays for main and screen. */
  software?: boolean;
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
  /** The canvas a decoder draws to; a new one replaces the old and takes over its picture. */
  | { type: "attach"; decoder: number; canvas: OffscreenCanvas }
  | ({ type: "configure"; decoder: number } & DecodeConfigure)
  | ({ type: "frame"; decoder: number; id: number } & DecodeFrame)
  /** Hands the canvas back in the reply, transferred; the decoder is forgotten. */
  | { type: "detach"; decoder: number }
  /** Forgets one decoder without a reply. */
  | { type: "close-decoder"; decoder: number }
  | { type: "close" };

export type DecodeFailure = "unsupported" | "decode_error";

export type DecodeResponse =
  | { type: "consumed"; decoder: number; id: number }
  /** How many frames wait in the decoder, how many pictures it drew, and when it last drew one. */
  | { type: "queue"; decoder: number; frames: number; drawn: number; lastDrawnAt: number | null }
  | { type: "keyframe-needed"; decoder: number }
  /** The size of the picture: sent with the first frame drawn, and whenever it changes. */
  | { type: "size"; decoder: number; width: number; height: number }
  /** The stream cannot be played; this decoder decodes no more until it is configured again. */
  | { type: "failed"; decoder: number; reason: DecodeFailure }
  /** The answer to `detach`: the canvas, handed back, or `null` when there was none. */
  | { type: "detached"; decoder: number; canvas: OffscreenCanvas | null };

/** What the runtime needs of its worker scope, so a test can stand in for it. */
export interface DecodeScope {
  postMessage(message: DecodeResponse, transfer?: Transferable[]): void;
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

interface DecoderState {
  id: number;
  canvas: OffscreenCanvas | null;
  context: OffscreenCanvasRenderingContext2D | null;
  drawn: Size | null;
  stream: DecodeConfigure | null;
  config: VideoDecoderConfig | null;
  decoder: VideoDecoder | null;
  epoch: number;
  awaitingKeyframe: boolean;
  lastSequence: number | null;
  lastKeyframeRequest: number | null;
  failures: number[];
  failed: boolean;
  queueTimer: number | null;
  playout: ReturnType<typeof createPlayoutDelay>;
  held: VideoFrame[];
  showTimer: number | null;
  drawnFrames: number;
  lastDrawnAt: number | null;
}

export function createDecodeRuntime(scope: DecodeScope): DecodeRuntime {
  const decoders = new Map<number, DecoderState>();

  const stateOf = (id: number) => decoders.get(id) ?? null;

  const requestKeyframe = (state: DecoderState) => {
    const now = scope.now();
    if (state.lastKeyframeRequest !== null &&
      now - state.lastKeyframeRequest < KEYFRAME_REQUEST_INTERVAL_MS) {
      return;
    }
    state.lastKeyframeRequest = now;
    scope.postMessage({ type: "keyframe-needed", decoder: state.id });
  };

  const draw = (state: DecoderState, frame: VideoFrame) => {
    try {
      if (state.canvas === null || state.context === null) return;
      const width = frame.displayWidth;
      const height = frame.displayHeight;
      if (state.canvas.width !== width || state.canvas.height !== height) {
        state.canvas.width = width;
        state.canvas.height = height;
      }
      state.context.drawImage(frame, 0, 0);
      state.drawnFrames += 1;
      state.lastDrawnAt = scope.now();
      if (state.drawn === null || state.drawn.width !== width || state.drawn.height !== height) {
        state.drawn = { width, height };
        scope.postMessage({ type: "size", decoder: state.id, width, height });
      }
    } finally {
      frame.close();
    }
  };

  /** Shows every held picture that is due, then waits for the next. */
  const showDue = (state: DecoderState) => {
    state.showTimer = null;
    while (state.held.length > 0) {
      const next = state.held[0]!;
      const wait = state.held.length > MAX_HELD_PICTURES
        ? 0 : state.playout.wait(next.timestamp, scope.now());
      if (wait > 0) {
        state.showTimer = scope.setTimeout(() => showDue(state), wait);
        return;
      }
      state.held.shift();
      draw(state, next);
    }
  };

  const present = (state: DecoderState, frame: VideoFrame) => {
    state.held.push(frame);
    if (state.showTimer === null) showDue(state);
  };

  const dropHeld = (state: DecoderState) => {
    if (state.showTimer !== null) scope.clearTimeout(state.showTimer);
    state.showTimer = null;
    for (const frame of state.held) frame.close();
    state.held = [];
    state.playout.reset();
  };

  const stopQueueReports = (state: DecoderState) => {
    if (state.queueTimer !== null) scope.clearInterval(state.queueTimer);
    state.queueTimer = null;
  };

  const closeDecoder = (state: DecoderState) => {
    stopQueueReports(state);
    dropHeld(state);
    if (state.decoder !== null && state.decoder.state !== "closed") state.decoder.close();
    state.decoder = null;
  };

  const fail = (state: DecoderState, reason: DecodeFailure) => {
    state.failed = true;
    closeDecoder(state);
    scope.postMessage({ type: "failed", decoder: state.id, reason });
  };

  const onDecoderError = (state: DecoderState) => {
    if (state.failed) return;
    const now = scope.now();
    state.failures = [...state.failures.filter((at) => now - at < FAILURE_WINDOW_MS), now];
    if (state.failures.length >= MAX_DECODER_FAILURES) {
      fail(state, "decode_error");
      return;
    }
    openDecoder(state);
  };

  const openDecoder = (state: DecoderState) => {
    if (state.config === null) return;
    closeDecoder(state);
    state.awaitingKeyframe = true;
    state.lastSequence = null;
    try {
      state.decoder = new scope.VideoDecoder({
        output: (frame) => present(state, frame),
        error: () => onDecoderError(state),
      });
      state.decoder.configure(state.config);
    } catch {
      fail(state, "unsupported");
      return;
    }
    state.queueTimer = scope.setInterval(() => {
      scope.postMessage({
        type: "queue",
        decoder: state.id,
        frames: state.decoder?.decodeQueueSize ?? 0,
        drawn: state.drawnFrames,
        lastDrawnAt: state.lastDrawnAt,
      });
    }, QUEUE_REPORT_INTERVAL_MS);
    requestKeyframe(state);
  };

  const configure = (state: DecoderState, next: DecodeConfigure) => {
    if (
      state.stream !== null &&
      state.stream.generation === next.generation &&
      state.stream.codec === next.codec &&
      state.stream.width === next.width &&
      state.stream.height === next.height &&
      state.stream.fps === next.fps &&
      state.stream.software === next.software
    ) {
      return;
    }
    state.epoch += 1;
    state.stream = next;
    state.failed = false;
    state.failures = [];
    state.lastKeyframeRequest = null;
    closeDecoder(state);
    state.awaitingKeyframe = true;
    state.lastSequence = null;
    const base = decoderConfig(next.codec, { width: next.width, height: next.height }, next.fps);
    if (base === null) {
      fail(state, "unsupported");
      return;
    }
    state.config = next.software === true
      ? { ...base, hardwareAcceleration: "prefer-software" }
      : base;
    const mine = state.epoch;
    const wanted = state.config;
    scope.VideoDecoder.isConfigSupported(wanted).then(
      (support) => {
        if (mine !== state.epoch) return;
        if (support.supported === true) openDecoder(state);
        else fail(state, "unsupported");
      },
      () => {
        if (mine === state.epoch) fail(state, "unsupported");
      },
    );
  };

  const decode = (state: DecoderState, frame: DecodeFrame) => {
    if (state.failed) return;
    if (state.decoder === null || state.decoder.state !== "configured") {
      requestKeyframe(state);
      return;
    }
    if (state.lastSequence !== null && frame.sequence <= state.lastSequence) return;
    if (!frame.keyframe && state.lastSequence !== null &&
      frame.sequence !== state.lastSequence + 1) {
      state.awaitingKeyframe = true;
    }
    if (state.awaitingKeyframe && !frame.keyframe) {
      requestKeyframe(state);
      return;
    }
    if (state.decoder.decodeQueueSize > MAX_DECODE_QUEUE) {
      if (!frame.keyframe) {
        state.awaitingKeyframe = true;
        requestKeyframe(state);
        return;
      }
      // Behind at a keyframe: start over from it rather than wait for the queue.
      if (state.config !== null) {
        state.decoder.reset();
        state.decoder.configure(state.config);
        dropHeld(state);
      }
    }
    try {
      state.decoder.decode(
        new scope.EncodedVideoChunk({
          type: frame.keyframe ? "key" : "delta",
          timestamp: frame.timestampUs,
          data: new Uint8Array(frame.message, frame.payloadOffset),
        }),
      );
    } catch {
      onDecoderError(state);
      return;
    }
    state.playout.arrived(frame.timestampUs, scope.now());
    state.awaitingKeyframe = false;
    state.lastSequence = frame.sequence;
  };

  const attach = (state: DecoderState, next: OffscreenCanvas) => {
    const nextContext = next.getContext("2d", { alpha: false, desynchronized: true });
    if (nextContext === null) return;
    // A new canvas keeps the picture the old one showed.
    if (state.canvas !== null && state.drawn !== null) {
      next.width = state.canvas.width;
      next.height = state.canvas.height;
      nextContext.drawImage(state.canvas, 0, 0);
    }
    state.canvas = next;
    state.context = nextContext;
  };

  const create = (id: number): DecoderState => ({
    id,
    canvas: null,
    context: null,
    drawn: null,
    stream: null,
    config: null,
    decoder: null,
    epoch: 0,
    awaitingKeyframe: true,
    lastSequence: null,
    lastKeyframeRequest: null,
    failures: [],
    failed: false,
    queueTimer: null,
    playout: createPlayoutDelay(),
    held: [],
    showTimer: null,
    drawnFrames: 0,
    lastDrawnAt: null,
  });

  const detach = (id: number) => {
    const state = stateOf(id);
    if (state === null) {
      scope.postMessage({ type: "detached", decoder: id, canvas: null });
      return;
    }
    const canvas = state.canvas;
    state.epoch += 1;
    closeDecoder(state);
    decoders.delete(id);
    if (canvas === null) {
      scope.postMessage({ type: "detached", decoder: id, canvas: null });
      return;
    }
    try {
      scope.postMessage({ type: "detached", decoder: id, canvas }, [canvas]);
    } catch {
      // A canvas that already drew has a rendering context and cannot be transferred again:
      // the page takes a fresh kept canvas and swaps it in at the first drawn frame.
      scope.postMessage({ type: "detached", decoder: id, canvas: null });
    }
  };

  return {
    handle(request) {
      switch (request.type) {
        case "attach": {
          const state = stateOf(request.decoder) ?? create(request.decoder);
          decoders.set(request.decoder, state);
          attach(state, request.canvas);
          return;
        }
        case "configure": {
          const state = stateOf(request.decoder) ?? create(request.decoder);
          decoders.set(request.decoder, state);
          configure(state, request);
          return;
        }
        case "frame": {
          const state = stateOf(request.decoder) ?? create(request.decoder);
          decoders.set(request.decoder, state);
          try { decode(state, request); }
          finally { scope.postMessage({ type: "consumed", decoder: state.id, id: request.id }); }
          return;
        }
        case "detach":
          detach(request.decoder);
          return;
        case "close-decoder": {
          const state = stateOf(request.decoder);
          if (state === null) return;
          state.epoch += 1;
          closeDecoder(state);
          decoders.delete(request.decoder);
          return;
        }
        case "close":
          for (const state of decoders.values()) {
            state.epoch += 1;
            closeDecoder(state);
          }
          decoders.clear();
      }
    },
  };
}
