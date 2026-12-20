// The decode worker's runtime (M6; design 4.11, MD-05), kept apart from the worker entry so it can
// be tested without a worker. One runtime hosts several decoders -- one per subscription -- each
// with its own canvas, queue, playout delay, keyframe pacing and failure window. The worker itself
// is shared by every `low` camera picture; a `main` camera and a screen each get their own.
//
//   - A decoder is configured from its stream's info, and again whenever the info changes the codec
//     or the size; until it is ready, and after any trouble, it waits for a keyframe and asks for
//     one (at most once a second, per decoder). The keyframe behind a new info comes before the
//     support check answered: it and what follows are kept and decoded once the decoder is open.
//   - A decoder that keeps up has at most `MAX_DECODE_QUEUE` frames waiting. A burst -- the frames
//     a late one held back, let go at once -- goes past that and drains in a moment, so it is
//     decoded; only a decoder that stays fuller for `DECODE_LAG_MS`, or holds
//     `MAX_DECODE_BURST`, is behind, and a delta frame that finds it so waits for the next
//     keyframe. A keyframe that finds it fuller starts the decoder over.
//   - A gap in the sequence (a frame that never came) breaks the chain: the frames after it wait
//     for a keyframe. The sequence jumps where the sharer skipped frames on purpose, but only ever
//     up to a keyframe, so a gap before a delta frame is a real loss.
//   - A decoder that fails is made anew and waits for a keyframe; three failures in ten seconds
//     end that stream as not playable. Other decoders in the runtime are untouched.
//   - The queue, the drawn count and which frame was drawn last are reported every half second
//     while a decoder runs, which the page turns into received/decoded fps and freeze time. Decoder
//     failures and frames turned back are told as `trouble`, for the page's stats.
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
  /** How many frames wait in the decoder, how many pictures it drew, and the timestamp of the
   * frame it drew last, `null` before the first. */
  | { type: "queue"; decoder: number; frames: number; drawn: number;
      drawnTimestampUs: number | null }
  | { type: "keyframe-needed"; decoder: number }
  /** Decoder failures and frames turned back since the last such message. */
  | { type: "trouble"; decoder: number; errors: number; dropped: number }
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

/** The most frames that wait in a decoder that keeps up. */
export const MAX_DECODE_QUEUE = 3;
/** How long a decoder may stay fuller than that before it counts as behind. */
export const DECODE_LAG_MS = 500;
/** The most frames that may wait in any decoder: more than a second's burst at 30 fps. */
export const MAX_DECODE_BURST = 48;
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
  /** The support check runs: the frames from its first keyframe on wait in `early`. */
  opening: boolean;
  early: DecodeFrame[];
  epoch: number;
  awaitingKeyframe: boolean;
  /** Since when the decoder has been fuller than `MAX_DECODE_QUEUE`. */
  fullSince: number | null;
  lastSequence: number | null;
  lastKeyframeRequest: number | null;
  failures: number[];
  failed: boolean;
  queueTimer: number | null;
  playout: ReturnType<typeof createPlayoutDelay>;
  held: VideoFrame[];
  showTimer: number | null;
  drawnFrames: number;
  drawnTimestampUs: number | null;
  /** Frames turned back since the last `trouble`. */
  dropped: number;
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

  const tellTrouble = (state: DecoderState, errors: number) => {
    const dropped = state.dropped;
    if (errors === 0 && dropped === 0) return;
    state.dropped = 0;
    scope.postMessage({ type: "trouble", decoder: state.id, errors, dropped });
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
      state.drawnTimestampUs = frame.timestamp;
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
    tellTrouble(state, 1);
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
    state.fullSince = null;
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
        drawnTimestampUs: state.drawnTimestampUs,
      });
      tellTrouble(state, 0);
    }, QUEUE_REPORT_INTERVAL_MS);
    if (state.early.length === 0) requestKeyframe(state);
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
    state.opening = false;
    state.early = [];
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
    state.opening = true;
    const opened = (supported: boolean) => {
      if (mine !== state.epoch) return;
      state.opening = false;
      if (!supported) {
        state.early = [];
        fail(state, "unsupported");
        return;
      }
      openDecoder(state);
      const early = state.early;
      state.early = [];
      for (const frame of early) decode(state, frame);
    };
    scope.VideoDecoder.isConfigSupported(wanted).then(
      (support) => opened(support.supported === true),
      () => opened(false),
    );
  };

  /** Keeps a frame that came before the decoder was ready, from a keyframe on. */
  const keepEarly = (state: DecoderState, frame: DecodeFrame): boolean => {
    if (!state.opening) return false;
    if (frame.keyframe) state.early = [frame];
    else if (state.early.length === 0 || state.early.length >= MAX_DECODE_BURST) return false;
    else state.early.push(frame);
    return true;
  };

  /** Whether the decoder is behind for good, not only taking a burst. */
  const behind = (state: DecoderState, queued: number): boolean => {
    if (queued <= MAX_DECODE_QUEUE) {
      state.fullSince = null;
      return false;
    }
    const now = scope.now();
    state.fullSince ??= now;
    return queued >= MAX_DECODE_BURST || now - state.fullSince >= DECODE_LAG_MS;
  };

  const decode = (state: DecoderState, frame: DecodeFrame) => {
    if (state.failed) return;
    if (state.decoder === null || state.decoder.state !== "configured") {
      if (keepEarly(state, frame)) return;
      state.dropped += 1;
      requestKeyframe(state);
      return;
    }
    if (state.lastSequence !== null && frame.sequence <= state.lastSequence) return;
    if (!frame.keyframe && state.lastSequence !== null &&
      frame.sequence !== state.lastSequence + 1) {
      state.awaitingKeyframe = true;
    }
    if (state.awaitingKeyframe && !frame.keyframe) {
      state.dropped += 1;
      requestKeyframe(state);
      return;
    }
    const queued = state.decoder.decodeQueueSize;
    const lagging = behind(state, queued);
    if (!frame.keyframe && lagging) {
      state.awaitingKeyframe = true;
      state.dropped += 1;
      requestKeyframe(state);
      return;
    }
    // Full at a keyframe: start over from it rather than wait for the queue.
    if (frame.keyframe && queued > MAX_DECODE_QUEUE && state.config !== null) {
      state.decoder.reset();
      state.decoder.configure(state.config);
      state.fullSince = null;
      dropHeld(state);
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
    opening: false,
    early: [],
    epoch: 0,
    awaitingKeyframe: true,
    fullSince: null,
    lastSequence: null,
    lastKeyframeRequest: null,
    failures: [],
    failed: false,
    queueTimer: null,
    playout: createPlayoutDelay(),
    held: [],
    showTimer: null,
    drawnFrames: 0,
    drawnTimestampUs: null,
    dropped: 0,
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
