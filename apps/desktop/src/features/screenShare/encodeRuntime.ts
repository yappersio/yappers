// The encode worker's runtime (T13, SS4; `docs/design/screen-share.md`, "The seam"; M5, MD-04 and
// MD-10), kept apart from the worker entry so it can be tested without a worker. It reads the
// frames of one capture track (a `ReadableStream` of `VideoFrame`s the page transferred) and
// encodes them with one `VideoEncoder` per encoding: a camera's `main` and `low`, or a screen's
// one. Every chunk the encoders produced is posted once per captured frame, as one M4 frame batch
// (`bridge/screenShareFrame.ts`), transferred once; the page hands that batch to the pipeline
// untouched.
//
//   - One capture feeds every encoder: the frame is cloned per encoder and every clone is closed.
//     An encoding whose frame rate is lower than the capture's takes every n-th frame (`low` at
//     15 of 30 fps takes every second).
//   - Every encoding has its own sequence counter, keyframe flag, timestamp base and reconfigure
//     timer. `targets` and `keyframe` name the encoding; an unknown encoding is ignored.
//   - The bitrate is applied with `configure`, at most once every 5 s unless the size or the
//     encoder (another level of the same codec) changes too.
//   - A keyframe is made on demand: at the start, after a size or encoder change or a new source,
//     and when the page asks. The next frame of that encoding after such a request is a keyframe.
//     A camera also makes one every `keyframeIntervalMs` of its own clock.
//   - A frame that arrives while an encoder is two frames behind is dropped for that encoding only;
//     the capture never waits for the encoder, and a dropped input frame breaks no chain.
//   - The output keeps a steady pace at each encoding's frame rate (owner report 2026-11-21: a
//     game window's capture arrives unevenly). A frame that comes sooner than one frame interval
//     after the last one is not dropped: it waits for its slot, and a newer frame replaces it there.
//     When no frame comes, the last one is encoded again: at the frame rate for
//     `IDLE_FULL_RATE_MS` after the last captured frame (a game's hitch, a capture that skips),
//     then once every `IDLE_REPEAT_MS` (a still screen: the viewers' picture never counts as
//     frozen). A keyframe request on a still screen is served from the last frame at once. Never
//     two frames inside one interval: no burst.
//   - A frame whose size is not the configured size is scaled with the canvas path. The camera's
//     `low` encoding always scales (`scale: true`, logged); a screen only falls back to it when
//     the capture ignored its cap (logged with the delivered and the wanted size).
//   - The frame header carries the track, the encoding and the temporal layer from
//     `metadata.svc?.temporalLayerId` (0 without it).
//   - Timestamps stay strictly increasing per encoding across a change of source.
//   - The runtime posts nothing after `stop`.

import {
  encodeFrameBatch,
  FRAME_HEADER_BYTES,
  writeFrameHeader,
  type MediaTrack,
} from "../../bridge/screenShareFrame";

import {
  cameraSizeForFrame, encoderConfig, type EncoderChoice, type Size,
} from "./screenSharePresets";

export interface EncodeEncoding {
  /** `0` main, `1` a camera's low one. */
  id: number;
  choice: EncoderChoice;
  size: Size;
  fps: number;
  bitrateBps: number;
  /** A keyframe at least this often (a camera's), else only on demand. */
  keyframeIntervalMs?: number;
  /** Scale to `size` with the canvas path, logging that it is used (a camera's low). */
  scale?: boolean;
  /** A screen's "Best for": sets the encoder's bitrate mode. */
  bestFor?: "motion" | "text";
}

export interface EncodeStart {
  readable: ReadableStream<VideoFrame>;
  /** One encoder per encoding: a camera's main and low, or a screen's one. */
  encodings: EncodeEncoding[];
  /** The share's number, as the frame header carries it. */
  generation: bigint;
  /** The publication this encoder feeds. */
  track: MediaTrack;
}

export interface EncodeTargets {
  /** The encoding these targets are for. */
  encoding: number;
  bitrateBps: number;
  fps: number;
  size: Size;
  /** The encoder to use: another level or acceleration of the same codec reconfigures at once. */
  choice: EncoderChoice;
  /** Whether the canvas path scales this encoding (a camera's low). */
  scale?: boolean;
  /** A screen's "Best for": sets the encoder's bitrate mode. */
  bestFor?: "motion" | "text";
}

export type EncodeRequest =
  | ({ type: "start" } & EncodeStart)
  /** A new capture track: every encoding's next frame is a keyframe. */
  | { type: "source"; readable: ReadableStream<VideoFrame> }
  | ({ type: "targets" } & EncodeTargets)
  | { type: "keyframe"; encoding: number }
  | { type: "stop" };

/** One record of the posted batch, for the pipeline's per-encoding decisions. */
export interface EncodeChunkInfo {
  encoding: number;
  keyframe: boolean;
  sequence: number;
  bytes: number;
}

/** What one encoding did since the previous post. */
export interface EncodeEncodingStats {
  encoding: number;
  /** Frames the capture offered this encoding (before the frame-rate skip). */
  captured: number;
  encoded: number;
  /** Input frames dropped because this encoder was two behind. */
  droppedQueue: number;
  /** Frames encoded again from the last captured one, to keep the pace (included in `encoded`). */
  repeated: number;
  /** Summed time from `encode` to its output, for the average. */
  encodeMsTotal: number;
  keyframes: number;
  bytes: number;
}

export type EncodeResponse =
  | { type: "resize"; encoding: number; size: Size }
  | {
      type: "chunks";
      /** One M4 frame batch: every chunk since the previous post, transferred once. */
      batch: ArrayBuffer;
      frames: EncodeChunkInfo[];
      stats: EncodeEncodingStats[];
    }
  | { type: "probe"; trackProcessor: boolean }
  /** The encoder or the capture failed: the runtime has stopped. */
  | { type: "error"; message: string };

/** What the runtime needs of its worker scope, so a test can stand in for it. */
export interface EncodeScope {
  postMessage(message: EncodeResponse, transfer?: Transferable[]): void;
  VideoEncoder: new (init: VideoEncoderInit) => VideoEncoder;
  /** A canvas's picture, or a frame again with another timestamp (a paced or repeated frame). */
  VideoFrame: new (source: OffscreenCanvas | VideoFrame, init: VideoFrameInit) => VideoFrame;
  OffscreenCanvas?: new (width: number, height: number) => OffscreenCanvas;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  /** A clock in milliseconds. */
  now(): number;
  /** The fallback scaler's line, for the lifecycle log. */
  log?(message: string): void;
}

export interface EncodeRuntime {
  handle(request: EncodeRequest): void;
}

/** The encoder may be this many frames behind before an input frame is dropped. */
export const MAX_ENCODE_QUEUE = 2;
/** The least time between two reconfigurations that change only the bitrate. */
export const MIN_RECONFIGURE_MS = 5_000;
/** A captured frame is kept when at least this share of a frame interval passed since the last. */
const FRAME_INTERVAL_SLACK = 0.85;
/** How long after the last captured frame the last one is repeated at the full frame rate. */
export const IDLE_FULL_RATE_MS = 1_000;
/** How often the last frame is repeated once the source has been still for longer. */
export const IDLE_REPEAT_MS = 1_000;
/** How many records one posted batch may carry: the bridge's push bound. */
const MAX_BATCH_RECORDS = 4;
/** A changed camera shape must repeat on this many frames before the encoder turns. */
export const CAMERA_SHAPE_STABLE_FRAMES = 2;

interface EncodingState {
  id: number;
  choice: EncoderChoice;
  size: Size;
  fps: number;
  bitrateBps: number;
  scale: boolean;
  bestFor: "motion" | "text" | undefined;
  keyframeEveryUs: number | null;
  encoder: VideoEncoder;
  sequence: number;
  forceKeyframe: boolean;
  lastKeyframeUs: number | null;
  /** The source timestamp of the last frame kept, in microseconds. */
  lastKept: number | null;
  /** The clock (`now`) when this encoding last encoded a frame. */
  lastEncodedAt: number | null;
  /** Whether the newest captured frame still waits for this encoding's next slot. */
  waiting: boolean;
  /** Camera shape seen but not yet stable on consecutive frames. */
  shapeCandidate: Size | null;
  shapeStreak: number;
  /** Whether any frame was encoded yet; the first frame takes its shape at once. */
  encodedOnce: boolean;
  /** The pacing timer: the waiting frame's slot, or the next repeat. */
  paceTimer: number | null;
  /** Added to a source timestamp to get the timestamp the viewers see. */
  timeOffset: number;
  lastOutput: number | null;
  lastConfigured: number;
  pending: EncodeTargets | null;
  pendingTimer: number | null;
  /** Frames the capture offered, and the every-n-th frame this encoding takes. */
  offered: number;
  every: number;
  /** Submission times of frames sent to the encoder, by timestamp. */
  submitted: Map<number, number>;
  scaler: { canvas: OffscreenCanvas; context: OffscreenCanvasRenderingContext2D } | null;
  scaledSize: string | null;
  captured: number;
  encoded: number;
  droppedQueue: number;
  repeated: number;
  encodeMsTotal: number;
  keyframes: number;
  bytes: number;
}

interface PendingChunk {
  encoding: number;
  chunk: EncodedVideoChunk;
  keyframe: boolean;
  sequence: number;
  bytes: number;
  temporal: number;
  timestampUs: number;
}

export function createEncodeRuntime(scope: EncodeScope): EncodeRuntime {
  let stopped = true;
  let generation = 0n;
  let track: MediaTrack = "screen";
  let source = 0;
  let reader: ReadableStreamDefaultReader<VideoFrame> | null = null;
  const encodings = new Map<number, EncodingState>();
  let pending: PendingChunk[] = [];
  let batchNumber = 0;
  let rebase = false;
  /** The capture's own rate: the fastest encoding's, for the every-n-th rule. */
  let captureFps = 30;
  /** The newest captured frame (a clone this runtime owns): a waiting frame, or the one repeated. */
  let latest: VideoFrame | null = null;
  /** The clock (`now`) when the capture last delivered a frame. */
  let lastCapturedAt = 0;

  const dropLatest = () => {
    latest?.close();
    latest = null;
  };

  const clearPace = (state: EncodingState) => {
    if (state.paceTimer !== null) scope.clearTimeout(state.paceTimer);
    state.paceTimer = null;
  };

  const stop = () => {
    stopped = true;
    source += 1;
    void reader?.cancel().catch(() => undefined);
    reader = null;
    for (const state of encodings.values()) {
      if (state.pendingTimer !== null) scope.clearTimeout(state.pendingTimer);
      clearPace(state);
      if (state.encoder.state !== "closed") state.encoder.close();
    }
    encodings.clear();
    dropLatest();
    pending = [];
  };

  const fail = (error: unknown) => {
    if (stopped) return;
    const message = error instanceof Error ? error.message : String(error);
    stop();
    scope.postMessage({ type: "error", message });
  };

  const configure = (state: EncodingState) => {
    state.encoder.configure(
      encoderConfig(state.choice, state.size, state.fps, state.bitrateBps, state.bestFor),
    );
    state.lastConfigured = scope.now();
  };

  const output = (state: EncodingState, chunk: EncodedVideoChunk, metadata?: EncodedVideoChunkMetadata) => {
    if (stopped) return;
    state.sequence += 1;
    const wanted = chunk.timestamp + state.timeOffset;
    const timestampUs =
      state.lastOutput === null ? wanted : Math.max(wanted, state.lastOutput + 1);
    state.lastOutput = timestampUs;
    const keyframe = chunk.type === "key";
    const submitted = state.submitted.get(chunk.timestamp);
    state.submitted.delete(chunk.timestamp);
    state.encoded += 1;
    state.bytes += chunk.byteLength;
    if (keyframe) state.keyframes += 1;
    if (submitted !== undefined) state.encodeMsTotal += Math.max(0, scope.now() - submitted);
    pending.push({
      encoding: state.id,
      chunk,
      keyframe,
      sequence: state.sequence,
      bytes: chunk.byteLength,
      temporal: metadata?.svc?.temporalLayerId ?? 0,
      timestampUs,
    });
  };

  /** Posts the oldest chunks as one batch: at most once per captured frame, transfers once. */
  const flush = () => {
    if (stopped || pending.length === 0) return;
    const count = Math.min(pending.length, MAX_BATCH_RECORDS);
    const batch = pending.splice(0, count);
    const records: Array<{ subscription: number; message: ArrayBuffer }> = [];
    const frames: EncodeChunkInfo[] = [];
    for (const entry of batch) {
      const state = encodings.get(entry.encoding);
      if (state === undefined) continue;
      const message = new ArrayBuffer(FRAME_HEADER_BYTES + entry.chunk.byteLength);
      writeFrameHeader(new DataView(message), {
        keyframe: entry.keyframe,
        codec: state.choice.codec,
        track,
        encoding: state.id,
        temporal: entry.temporal,
        generation,
        sequence: entry.sequence,
        timestampUs: entry.timestampUs,
        captureUnixUs: 0,
      });
      entry.chunk.copyTo(new Uint8Array(message, FRAME_HEADER_BYTES));
      records.push({ subscription: 0, message });
      frames.push({
        encoding: entry.encoding,
        keyframe: entry.keyframe,
        sequence: entry.sequence,
        bytes: entry.bytes,
      });
    }
    if (records.length === 0) return;
    const stats = [...encodings.values()].map((state) => {
      const entry: EncodeEncodingStats = {
        encoding: state.id,
        captured: state.captured,
        encoded: state.encoded,
        droppedQueue: state.droppedQueue,
        repeated: state.repeated,
        encodeMsTotal: state.encodeMsTotal,
        keyframes: state.keyframes,
        bytes: state.bytes,
      };
      state.captured = 0;
      state.encoded = 0;
      state.droppedQueue = 0;
      state.repeated = 0;
      state.encodeMsTotal = 0;
      state.keyframes = 0;
      state.bytes = 0;
      return entry;
    });
    const posted = encodeFrameBatch(batchNumber, records);
    scope.postMessage(
      { type: "chunks", batch: posted, frames, stats },
      [posted],
    );
    batchNumber += 1;
  };

  /** One frame interval of `state`, in microseconds. */
  const intervalUs = (state: EncodingState) => 1_000_000 / state.fps;

  /** How long, in microseconds, a frame captured at `timestamp` must wait for its slot (0: none). */
  const waitUs = (state: EncodingState, timestamp: number) =>
    state.lastKept === null
      ? 0
      : Math.max(0, state.lastKept + intervalUs(state) * FRAME_INTERVAL_SLACK - timestamp);

  /** Whether `frame`'s pixels lie turned or mirrored: an encoder keeps them so, and the encoded
   *  frames carry no rotation of their own. */
  const turned = (frame: VideoFrame): boolean => {
    const { rotation = 0, flip = false } = frame as VideoFrame & { rotation?: number; flip?: boolean };
    return rotation !== 0 || flip;
  };

  /** `frame` upright at `state.size`, drawn through the canvas when it is not already. */
  const fitted = (state: EncodingState, frame: VideoFrame, camera: boolean): VideoFrame => {
    if (
      !turned(frame) &&
      frame.displayWidth === state.size.width &&
      frame.displayHeight === state.size.height
    ) {
      return frame;
    }
    if (scope.OffscreenCanvas === undefined) return frame;
    if (
      state.scaler === null ||
      state.scaler.canvas.width !== state.size.width ||
      state.scaler.canvas.height !== state.size.height
    ) {
      const canvas = new scope.OffscreenCanvas(state.size.width, state.size.height);
      const context = canvas.getContext("2d");
      if (context === null) return frame;
      state.scaler = { canvas, context };
    }
    const wanted = `${frame.displayWidth}x${frame.displayHeight} -> ${state.size.width}x${state.size.height}`;
    if (state.scaledSize !== wanted) {
      state.scaledSize = wanted;
      scope.log?.(
        state.scale
          ? `camera low: canvas scaling ${wanted}`
          : camera
            ? `camera: canvas scaling ${wanted}`
            : `screen fallback: canvas scaling ${wanted}`,
      );
    }
    const { context, canvas } = state.scaler;
    if (camera) {
      // A camera picture fills its frame: no bars, crop the overflow instead.
      const scale = Math.max(
        state.size.width / frame.displayWidth,
        state.size.height / frame.displayHeight,
      );
      const width = frame.displayWidth * scale;
      const height = frame.displayHeight * scale;
      context.drawImage(
        frame,
        (state.size.width - width) / 2,
        (state.size.height - height) / 2,
        width,
        height,
      );
      return new scope.VideoFrame(canvas, { timestamp: frame.timestamp });
    }
    // A screen keeps its whole picture, fitted with its aspect ratio inside the rectangle.
    const scale = Math.min(
      state.size.width / frame.displayWidth,
      state.size.height / frame.displayHeight,
    );
    const width = frame.displayWidth * scale;
    const height = frame.displayHeight * scale;
    context.fillStyle = "#000";
    context.fillRect(0, 0, state.size.width, state.size.height);
    context.drawImage(frame, (state.size.width - width) / 2, (state.size.height - height) / 2, width, height);
    return new scope.VideoFrame(canvas, { timestamp: frame.timestamp });
  };

  const sameSize = (left: Size, right: Size) =>
    left.width === right.width && left.height === right.height;

  const applyCameraShape = (state: EncodingState, size: Size) => {
    state.size = size;
    state.shapeCandidate = null;
    state.shapeStreak = 0;
    state.forceKeyframe = true;
    configure(state);
    scope.postMessage({ type: "resize", encoding: state.id, size });
  };

  const shapeCameraState = (state: EncodingState, frame: VideoFrame) => {
    if (track !== "camera") return;
    const wanted = cameraSizeForFrame(
      { width: frame.displayWidth, height: frame.displayHeight },
      state.size,
    );
    if (sameSize(wanted, state.size)) {
      state.shapeCandidate = null;
      state.shapeStreak = 0;
      return;
    }
    if (!state.encodedOnce) {
      applyCameraShape(state, wanted);
      return;
    }
    if (state.shapeCandidate !== null && sameSize(state.shapeCandidate, wanted)) {
      state.shapeStreak += 1;
    } else {
      state.shapeCandidate = wanted;
      state.shapeStreak = 1;
    }
    if (state.shapeStreak >= CAMERA_SHAPE_STABLE_FRAMES) {
      applyCameraShape(state, wanted);
    }
  };

  const onFrame = (frame: VideoFrame) => {
    if (stopped) return;
    if (rebase) {
      rebase = false;
      for (const state of encodings.values()) {
        state.lastKept = null;
        state.timeOffset =
          state.lastOutput === null
            ? 0
            : state.lastOutput + Math.round(1_000_000 / state.fps) - frame.timestamp;
      }
    }
    dropLatest();
    latest = frame.clone();
    lastCapturedAt = scope.now();
    for (const state of encodings.values()) {
      state.captured += 1;
      const offered = state.offered;
      state.offered += 1;
      state.waiting = false;
      shapeCameraState(state, frame);
      if (state.every > 1 && offered % state.every !== 0) continue;
      if (state.encoder.state !== "configured") continue;
      const wait = waitUs(state, frame.timestamp);
      if (wait > 0) {
        // Too soon after the last one: it waits for its slot instead of being lost.
        state.waiting = true;
        schedulePace(state, wait / 1_000);
        continue;
      }
      encodeFrom(state, frame, frame.timestamp, false);
    }
    flush();
  };

  /**
   * Encodes `frame` for `state` at `timestamp` (another timestamp than the frame's own makes a
   * new frame for it), then plans this encoding's next repeat. A full encoder queue drops it.
   */
  const encodeFrom = (state: EncodingState, frame: VideoFrame, timestamp: number, repeat: boolean) => {
    if (state.encoder.encodeQueueSize > MAX_ENCODE_QUEUE) {
      state.droppedQueue += 1;
      state.waiting = false;
      schedulePace(state, intervalUs(state) / 1_000);
      return;
    }
    state.lastKept = timestamp;
    state.lastEncodedAt = scope.now();
    state.waiting = false;
    const clone =
      timestamp === frame.timestamp ? frame.clone() : new scope.VideoFrame(frame, { timestamp });
    const input = fitted(state, clone, track === "camera");
    try {
      const keyFrame =
        state.forceKeyframe ||
        (state.keyframeEveryUs !== null &&
          (state.lastKeyframeUs === null ||
            timestamp < state.lastKeyframeUs ||
            timestamp - state.lastKeyframeUs >= state.keyframeEveryUs));
      state.forceKeyframe = false;
      if (keyFrame) state.lastKeyframeUs = timestamp;
      if (repeat) state.repeated += 1;
      state.submitted.set(input.timestamp, scope.now());
      state.encoder.encode(input, keyFrame ? { keyFrame: true } : undefined);
      state.encodedOnce = true;
    } finally {
      if (input !== clone) input.close();
      clone.close();
    }
    const stillFor = scope.now() - lastCapturedAt;
    schedulePace(state, stillFor < IDLE_FULL_RATE_MS ? intervalUs(state) / 1_000 : IDLE_REPEAT_MS);
  };

  /** Runs `state`'s pacing step in `ms`, replacing the step planned before. */
  const schedulePace = (state: EncodingState, ms: number) => {
    clearPace(state);
    state.paceTimer = scope.setTimeout(() => {
      state.paceTimer = null;
      pace(state);
    }, Math.max(0, Math.ceil(ms)));
  };

  /**
   * One pacing step of `state`: the waiting frame in its slot, or else the last frame again with
   * its timestamp moved on by the time that passed.
   */
  const pace = (state: EncodingState) => {
    if (stopped || latest === null || state.encoder.state !== "configured") return;
    const elapsedUs = state.lastEncodedAt === null ? 0 : (scope.now() - state.lastEncodedAt) * 1_000;
    const slot =
      state.lastKept === null
        ? latest.timestamp
        : Math.round(state.lastKept + Math.max(intervalUs(state), elapsedUs));
    if (state.waiting) {
      encodeFrom(state, latest, Math.max(latest.timestamp, slot), false);
    } else {
      encodeFrom(state, latest, slot, true);
    }
    flush();
  };

  const pump = async (frames: ReadableStream<VideoFrame>, id: number) => {
    const current = frames.getReader();
    reader = current;
    try {
      for (;;) {
        const { done, value } = await current.read();
        if (done) {
          flush();
          return;
        }
        if (id !== source || stopped) {
          value.close();
          return;
        }
        try {
          onFrame(value);
        } finally {
          value.close();
        }
      }
    } catch (error) {
      // A source that was replaced or stopped is cancelled on purpose.
      if (id === source && !stopped) fail(error);
    } finally {
      current.releaseLock();
    }
  };

  const clearPending = (state: EncodingState) => {
    if (state.pendingTimer !== null) scope.clearTimeout(state.pendingTimer);
    state.pendingTimer = null;
    state.pending = null;
  };

  const applyTargets = (next: EncodeTargets) => {
    const state = encodings.get(next.encoding);
    if (state === undefined) return;
    if (next.scale !== undefined) state.scale = next.scale;
    const encoderChanged =
      next.choice.codecString !== state.choice.codecString ||
      next.choice.hardwareAcceleration !== state.choice.hardwareAcceleration;
    const bestForChanged = next.bestFor !== undefined && next.bestFor !== state.bestFor;
    if (next.bestFor !== undefined) state.bestFor = next.bestFor;
    const sizeChanged = next.size.width !== state.size.width || next.size.height !== state.size.height;
    const restarts = sizeChanged || encoderChanged || bestForChanged;
    if (!restarts && next.fps === state.fps && next.bitrateBps === state.bitrateBps) {
      clearPending(state);
      return;
    }
    if (!restarts) {
      const wait = state.lastConfigured + MIN_RECONFIGURE_MS - scope.now();
      if (wait > 0) {
        // Later, and then with the newest targets asked for by then.
        state.pending = next;
        state.pendingTimer ??= scope.setTimeout(() => {
          state.pendingTimer = null;
          const latest = state.pending;
          state.pending = null;
          if (latest !== null && !stopped) applyTargets(latest);
        }, wait);
        return;
      }
    }
    clearPending(state);
    if (sizeChanged) {
      state.shapeCandidate = null;
      state.shapeStreak = 0;
    }
    state.size = next.size;
    state.fps = next.fps;
    state.bitrateBps = next.bitrateBps;
    state.choice = next.choice;
    state.every = Math.max(1, Math.round(captureFps / state.fps));
    configure(state);
    if (restarts) state.forceKeyframe = true;
  };

  return {
    handle(request) {
      switch (request.type) {
        case "start": {
          if (!stopped) stop();
          stopped = false;
          generation = request.generation;
          track = request.track;
          captureFps = Math.max(...request.encodings.map((each) => each.fps), 1);
          for (const encoding of request.encodings) {
            const state: EncodingState = {
              id: encoding.id,
              choice: encoding.choice,
              size: encoding.size,
              fps: encoding.fps,
              bitrateBps: encoding.bitrateBps,
              scale: encoding.scale === true,
              bestFor: encoding.bestFor,
              keyframeEveryUs:
                encoding.keyframeIntervalMs === undefined
                  ? null
                  : encoding.keyframeIntervalMs * 1_000,
              encoder: null as unknown as VideoEncoder,
              sequence: 0,
              forceKeyframe: true,
              lastKeyframeUs: null,
              lastKept: null,
              lastEncodedAt: null,
              waiting: false,
              shapeCandidate: null,
              shapeStreak: 0,
              encodedOnce: false,
              paceTimer: null,
              timeOffset: 0,
              lastOutput: null,
              lastConfigured: 0,
              pending: null,
              pendingTimer: null,
              offered: 0,
              every: Math.max(1, Math.round(captureFps / encoding.fps)),
              submitted: new Map(),
              scaler: null,
              scaledSize: null,
              captured: 0,
              encoded: 0,
              droppedQueue: 0,
              repeated: 0,
              encodeMsTotal: 0,
              keyframes: 0,
              bytes: 0,
            };
            try {
              state.encoder = new scope.VideoEncoder({
                output: (chunk, metadata) => output(state, chunk, metadata),
                error: fail,
              });
              configure(state);
            } catch (error) {
              fail(error);
              return;
            }
            encodings.set(state.id, state);
          }
          pending = [];
          batchNumber = 0;
          rebase = false;
          source += 1;
          void pump(request.readable, source);
          return;
        }
        case "source":
          if (stopped) return;
          source += 1;
          void reader?.cancel().catch(() => undefined);
          dropLatest();
          for (const state of encodings.values()) {
            clearPace(state);
            state.forceKeyframe = true;
            state.lastKept = null;
            state.lastEncodedAt = null;
            state.waiting = false;
            state.shapeCandidate = null;
            state.shapeStreak = 0;
            state.encodedOnce = false;
            state.offered = 0;
          }
          rebase = true;
          void pump(request.readable, source);
          return;
        case "targets":
          if (!stopped) applyTargets(request);
          return;
        case "keyframe": {
          const state = encodings.get(request.encoding);
          if (state === undefined) return;
          state.forceKeyframe = true;
          // A still screen sends nothing new: the keyframe comes from the last frame, in its slot.
          if (!stopped && latest !== null && state.lastEncodedAt !== null) {
            const due = state.lastEncodedAt + (intervalUs(state) / 1_000) * FRAME_INTERVAL_SLACK;
            schedulePace(state, due - scope.now());
          }
          return;
        }
        case "stop":
          stop();
      }
    },
  };
}
