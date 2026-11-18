// The encode worker's runtime (T13, SS4; `docs/design/screen-share.md`, "The seam"), kept apart
// from the worker entry so it can be tested without a worker. It reads the frames of a capture
// track (a `ReadableStream` of `VideoFrame`s the page transferred), encodes them with WebCodecs
// and posts each encoded frame back as a frame message (`bridge/screenShareFrame.ts`): its header
// and the encoded bytes in one transferred `ArrayBuffer`, which the page sends with one raw
// invoke.
//
//   - The frame rate is held by skipping captured frames, which needs no reconfiguration; the
//     bitrate is applied with `configure`, at most once every 5 s unless the size or the encoder
//     (another level of the same codec) changes too.
//   - A keyframe is made on demand: at the start, after a size or encoder change or a new source,
//     and when the page asks. The next frame after such a request is encoded as a keyframe. A
//     camera also makes one every `keyframeIntervalMs` of its own clock, so a viewer that lost a
//     frame recovers within it without asking.
//   - A frame that arrives while the encoder is two frames behind is dropped: the capture never
//     waits for the encoder, and a dropped input frame breaks no chain.
//   - A frame whose size is not the configured size is scaled before it is encoded.
//   - Timestamps stay strictly increasing across a change of source, whose clock starts elsewhere.
//   - The runtime posts nothing after `stop`.

import {
  FRAME_HEADER_BYTES,
  writeFrameHeader,
  type MediaTrack,
} from "../../bridge/screenShareFrame";

import { encoderConfig, type EncoderChoice, type Size } from "./screenSharePresets";

export interface EncodeStart {
  readable: ReadableStream<VideoFrame>;
  choice: EncoderChoice;
  size: Size;
  fps: number;
  bitrateBps: number;
  /** The share's number, as the frame header carries it. */
  generation: bigint;
  /** The publication this encoder feeds. */
  track: MediaTrack;
  /** The encoding this encoder produces: `0` main, `1` a camera's low one. */
  encoding: number;
  /** A keyframe at least this often (a camera's), else only on demand. */
  keyframeIntervalMs?: number;
}

export interface EncodeTargets {
  bitrateBps: number;
  fps: number;
  size: Size;
  /** The encoder to use: another level or acceleration of the same codec reconfigures at once. */
  choice: EncoderChoice;
}

export type EncodeRequest =
  | ({ type: "start" } & EncodeStart)
  /** A new capture track: the next frame is a keyframe. */
  | { type: "source"; readable: ReadableStream<VideoFrame> }
  | ({ type: "targets" } & EncodeTargets)
  | { type: "keyframe" }
  | { type: "stop" };

export type EncodeResponse =
  | {
      type: "chunk";
      message: ArrayBuffer;
      keyframe: boolean;
      sequence: number;
      encoding: number;
    }
  /** The encoder or the capture failed: the runtime has stopped. */
  | { type: "error"; message: string };

/** What the runtime needs of its worker scope, so a test can stand in for it. */
export interface EncodeScope {
  postMessage(message: EncodeResponse, transfer?: Transferable[]): void;
  VideoEncoder: new (init: VideoEncoderInit) => VideoEncoder;
  VideoFrame: new (source: OffscreenCanvas, init: VideoFrameInit) => VideoFrame;
  OffscreenCanvas?: new (width: number, height: number) => OffscreenCanvas;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  /** A clock in milliseconds. */
  now(): number;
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

export function createEncodeRuntime(scope: EncodeScope): EncodeRuntime {
  let encoder: VideoEncoder | null = null;
  let choice: EncoderChoice | null = null;
  let generation = 0n;
  let track: MediaTrack = "screen";
  let encoding = 0;
  let size: Size = { width: 0, height: 0 };
  let fps = 30;
  let bitrateBps = 0;
  let stopped = true;
  let sequence = 0;
  let forceKeyframe = true;
  /** The periodic keyframe's interval and the source timestamp of the last keyframe, in us. */
  let keyframeEveryUs: number | null = null;
  let lastKeyframeUs: number | null = null;
  let source = 0;
  let reader: ReadableStreamDefaultReader<VideoFrame> | null = null;
  /** The source timestamp of the last frame kept, in microseconds. */
  let lastKept: number | null = null;
  /** Added to a source timestamp to get the timestamp the viewers see. */
  let timeOffset = 0;
  let lastOutput: number | null = null;
  let rebase = false;
  let lastConfigured = 0;
  let pending: EncodeTargets | null = null;
  let pendingTimer: number | null = null;
  let scaler: { canvas: OffscreenCanvas; context: OffscreenCanvasRenderingContext2D } | null = null;

  const fail = (error: unknown) => {
    if (stopped) return;
    const message = error instanceof Error ? error.message : String(error);
    stop();
    scope.postMessage({ type: "error", message });
  };

  const configure = () => {
    if (encoder === null || choice === null) return;
    encoder.configure(encoderConfig(choice, size, fps, bitrateBps));
    lastConfigured = scope.now();
  };

  const output = (chunk: EncodedVideoChunk) => {
    if (stopped || choice === null) return;
    const message = new ArrayBuffer(FRAME_HEADER_BYTES + chunk.byteLength);
    sequence += 1;
    const wanted = chunk.timestamp + timeOffset;
    const timestampUs = lastOutput === null ? wanted : Math.max(wanted, lastOutput + 1);
    lastOutput = timestampUs;
    const keyframe = chunk.type === "key";
    writeFrameHeader(new DataView(message), {
      keyframe,
      codec: choice.codec,
      track,
      encoding,
      temporal: 0,
      generation,
      sequence,
      timestampUs,
      captureUnixUs: 0,
    });
    chunk.copyTo(new Uint8Array(message, FRAME_HEADER_BYTES));
    scope.postMessage({ type: "chunk", message, keyframe, sequence, encoding }, [message]);
  };

  /** Whether a frame captured at `timestamp` follows the last one kept too closely. */
  const tooSoon = (timestamp: number) =>
    lastKept !== null &&
    timestamp >= lastKept &&
    timestamp - lastKept < (1_000_000 / fps) * FRAME_INTERVAL_SLACK;

  /** `frame` at the configured size, scaled when it is another; `frame` itself when it fits. */
  const fitted = (frame: VideoFrame): VideoFrame => {
    if (frame.displayWidth === size.width && frame.displayHeight === size.height) return frame;
    if (scope.OffscreenCanvas === undefined) return frame;
    if (
      scaler === null ||
      scaler.canvas.width !== size.width ||
      scaler.canvas.height !== size.height
    ) {
      const canvas = new scope.OffscreenCanvas(size.width, size.height);
      const context = canvas.getContext("2d");
      if (context === null) return frame;
      scaler = { canvas, context };
    }
    // Capture orientation/source changes can differ from the negotiated rectangle.
    // Preserve the picture's aspect ratio inside it instead of stretching its pixels.
    const scale = Math.min(size.width / frame.displayWidth, size.height / frame.displayHeight);
    const width = frame.displayWidth * scale;
    const height = frame.displayHeight * scale;
    scaler.context.fillStyle = "#000";
    scaler.context.fillRect(0, 0, size.width, size.height);
    scaler.context.drawImage(frame, (size.width - width) / 2, (size.height - height) / 2, width, height);
    return new scope.VideoFrame(scaler.canvas, { timestamp: frame.timestamp });
  };

  const onFrame = (frame: VideoFrame) => {
    if (stopped || encoder === null || encoder.state !== "configured") return;
    if (rebase) {
      // A new source's clock starts elsewhere: continue from the last timestamp sent.
      rebase = false;
      lastKept = null;
      timeOffset =
        lastOutput === null ? 0 : lastOutput + Math.round(1_000_000 / fps) - frame.timestamp;
    }
    if (tooSoon(frame.timestamp)) return;
    if (encoder.encodeQueueSize > MAX_ENCODE_QUEUE) return;
    lastKept = frame.timestamp;
    const input = fitted(frame);
    try {
      const keyFrame = forceKeyframe || (keyframeEveryUs !== null && (lastKeyframeUs === null ||
        frame.timestamp < lastKeyframeUs || frame.timestamp - lastKeyframeUs >= keyframeEveryUs));
      forceKeyframe = false;
      if (keyFrame) lastKeyframeUs = frame.timestamp;
      encoder.encode(input, keyFrame ? { keyFrame: true } : undefined);
    } finally {
      if (input !== frame) input.close();
    }
  };

  const pump = async (frames: ReadableStream<VideoFrame>, id: number) => {
    const current = frames.getReader();
    reader = current;
    try {
      for (;;) {
        const { done, value } = await current.read();
        if (done) return;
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

  const clearPending = () => {
    if (pendingTimer !== null) scope.clearTimeout(pendingTimer);
    pendingTimer = null;
    pending = null;
  };

  const stop = () => {
    stopped = true;
    source += 1;
    clearPending();
    void reader?.cancel().catch(() => undefined);
    reader = null;
    if (encoder !== null && encoder.state !== "closed") encoder.close();
    encoder = null;
    scaler = null;
  };

  const applyTargets = (next: EncodeTargets) => {
    fps = next.fps;
    const encoderChanged =
      choice === null ||
      next.choice.codecString !== choice.codecString ||
      next.choice.hardwareAcceleration !== choice.hardwareAcceleration;
    const sizeChanged = next.size.width !== size.width || next.size.height !== size.height;
    const restarts = sizeChanged || encoderChanged;
    if (!restarts && next.bitrateBps === bitrateBps) {
      clearPending();
      return;
    }
    if (!restarts) {
      const wait = lastConfigured + MIN_RECONFIGURE_MS - scope.now();
      if (wait > 0) {
        // Later, and then with the newest targets asked for by then.
        pending = next;
        pendingTimer ??= scope.setTimeout(() => {
          pendingTimer = null;
          const latest = pending;
          pending = null;
          if (latest !== null && !stopped) applyTargets(latest);
        }, wait);
        return;
      }
    }
    clearPending();
    size = next.size;
    bitrateBps = next.bitrateBps;
    choice = next.choice;
    configure();
    if (restarts) forceKeyframe = true;
  };

  return {
    handle(request) {
      switch (request.type) {
        case "start": {
          if (!stopped) stop();
          stopped = false;
          choice = request.choice;
          generation = request.generation;
          track = request.track;
          encoding = request.encoding;
          size = request.size;
          fps = request.fps;
          bitrateBps = request.bitrateBps;
          sequence = 0;
          forceKeyframe = true;
          keyframeEveryUs = request.keyframeIntervalMs === undefined
            ? null : request.keyframeIntervalMs * 1_000;
          lastKeyframeUs = null;
          lastKept = null;
          timeOffset = 0;
          lastOutput = null;
          rebase = false;
          lastConfigured = 0;
          try {
            encoder = new scope.VideoEncoder({ output, error: fail });
            configure();
          } catch (error) {
            fail(error);
            return;
          }
          source += 1;
          void pump(request.readable, source);
          return;
        }
        case "source":
          if (stopped) return;
          source += 1;
          void reader?.cancel().catch(() => undefined);
          forceKeyframe = true;
          rebase = true;
          void pump(request.readable, source);
          return;
        case "targets":
          if (!stopped) applyTargets(request);
          return;
        case "keyframe":
          forceKeyframe = true;
          return;
        case "stop":
          stop();
      }
    },
  };
}
