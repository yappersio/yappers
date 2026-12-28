import { describe, expect, it } from "vitest";

import {
  encodeFrameBatch,
  readFrameBatch,
  readFrameMessage,
  FRAME_HEADER_BYTES,
} from "../../bridge/screenShareFrame";

import {
  createEncodeRuntime,
  IDLE_FULL_RATE_MS,
  IDLE_REPEAT_MS,
  MAX_ENCODE_QUEUE,
  MIN_RECONFIGURE_MS,
  type EncodeEncoding,
  type EncodeRequest,
  type EncodeResponse,
  type EncodeStart,
  type EncodeTargets,
} from "./encodeRuntime";
import type { EncoderChoice } from "./screenSharePresets";

// A worker scope with fakes for what WebCodecs would do, and a manual clock and timers: the runtime
// reads frames from a stream the test feeds and posts the batches the test then reads.

class FakeFrame {
  closed = false;
  cloneCount = 0;
  constructor(
    readonly timestamp: number,
    readonly displayWidth = 1_280,
    readonly displayHeight = 720,
  ) {}
  clone(): FakeFrame {
    this.cloneCount += 1;
    const { rotation = 0, flip = false } = this as FakeFrame & { rotation?: number; flip?: boolean };
    return Object.assign(new FakeFrame(this.timestamp, this.displayWidth, this.displayHeight), { rotation, flip });
  }
  close() {
    this.closed = true;
  }
}

class FakeEncoder {
  static instances: FakeEncoder[] = [];
  state: "unconfigured" | "configured" | "closed" = "unconfigured";
  encodeQueueSize = 0;
  configs: VideoEncoderConfig[] = [];
  encoded: Array<{ frame: FakeFrame; options: VideoEncoderEncodeOptions | undefined }> = [];
  auto = true;
  constructor(readonly init: VideoEncoderInit) {
    FakeEncoder.instances.push(this);
  }
  configure(config: VideoEncoderConfig) {
    this.configs.push(config);
    this.state = "configured";
  }
  encode(frame: FakeFrame, options?: VideoEncoderEncodeOptions) {
    this.encoded.push({ frame, options });
    if (this.auto) this.emit(options?.keyFrame === true ? "key" : "delta", frame.timestamp);
  }
  close() {
    this.state = "closed";
  }
  emit(
    type: "key" | "delta",
    timestamp: number,
    metadata: EncodedVideoChunkMetadata = {},
    bytes: number[] = [1, 2, 3],
  ) {
    this.init.output(
      {
        type,
        timestamp,
        byteLength: bytes.length,
        copyTo: (destination: Uint8Array) => destination.set(bytes),
      } as unknown as EncodedVideoChunk,
      metadata,
    );
  }
}

class FakeCanvas {
  drawn: Array<{ frame: FakeFrame; x: number; y: number; width: number; height: number }> = [];
  fills: Array<{ color: string; x: number; y: number; width: number; height: number }> = [];
  constructor(
    public width: number,
    public height: number,
  ) {}
  getContext() {
    const context = {
      fillStyle: "",
      fillRect: (x: number, y: number, width: number, height: number) =>
        this.fills.push({ color: context.fillStyle, x, y, width, height }),
      drawImage: (frame: FakeFrame, x: number, y: number, width: number, height: number) =>
        this.drawn.push({ frame, x, y, width, height }),
    };
    return context;
  }
}

class FakeScaledFrame extends FakeFrame {
  constructor(
    readonly canvas: FakeCanvas | FakeFrame,
    init: { timestamp: number },
  ) {
    super(
      init.timestamp,
      canvas instanceof FakeFrame ? canvas.displayWidth : canvas.width,
      canvas instanceof FakeFrame ? canvas.displayHeight : canvas.height,
    );
  }
}

const H264: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.640028",
  hardwareAcceleration: "prefer-hardware",
};

const LOW: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.64001e",
  hardwareAcceleration: "prefer-software",
};

const GENERATION = 2n ** 64n - 3n;

function main(overrides: Partial<EncodeEncoding> = {}): EncodeEncoding {
  return {
    id: 0,
    choice: H264,
    size: { width: 1_280, height: 720 },
    fps: 30,
    bitrateBps: 2_500_000,
    keyframeIntervalMs: 3_000,
    ...overrides,
  };
}

function low(overrides: Partial<EncodeEncoding> = {}): EncodeEncoding {
  return {
    id: 1,
    choice: LOW,
    size: { width: 320, height: 180 },
    fps: 15,
    bitrateBps: 150_000,
    keyframeIntervalMs: 3_000,
    scale: true,
    ...overrides,
  };
}

function targets(change: Partial<EncodeTargets> = {}): EncodeRequest {
  return {
    type: "targets",
    encoding: 0,
    bitrateBps: 2_500_000,
    fps: 30,
    size: { width: 1_280, height: 720 },
    choice: H264,
    ...change,
  };
}

function harness() {
  FakeEncoder.instances = [];
  let now = 0;
  let nextTimer = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  const posted: Array<{ response: EncodeResponse; transfer: Transferable[] | undefined }> = [];
  const logs: string[] = [];
  const runtime = createEncodeRuntime({
    postMessage: (response, transfer) => posted.push({ response, transfer }),
    VideoEncoder: FakeEncoder as unknown as new (init: VideoEncoderInit) => VideoEncoder,
    VideoFrame: FakeScaledFrame as unknown as new (
      source: OffscreenCanvas | VideoFrame,
      init: VideoFrameInit,
    ) => VideoFrame,
    OffscreenCanvas: FakeCanvas as unknown as new (w: number, h: number) => OffscreenCanvas,
    setTimeout: (callback, ms) => {
      const id = nextTimer++;
      timers.set(id, { at: now + ms, callback });
      return id;
    },
    clearTimeout: (id) => void timers.delete(id),
    now: () => now,
    log: (message) => logs.push(message),
  });

  /** A capture stream the test feeds. */
  function source() {
    let controller!: ReadableStreamDefaultController<FakeFrame>;
    let cancelled = false;
    const readable = new ReadableStream<FakeFrame>({
      start: (c) => void (controller = c),
      cancel: () => void (cancelled = true),
    });
    return {
      readable: readable as unknown as ReadableStream<VideoFrame>,
      feed: async (...frames: FakeFrame[]) => {
        for (const frame of frames) controller.enqueue(frame);
        await settle();
      },
      end: async () => {
        controller.close();
        await settle();
      },
      get cancelled() {
        return cancelled;
      },
    };
  }

  const start = (encodings: EncodeEncoding[] = [main(), low()], overrides: Partial<EncodeStart> = {}) => {
    const capture = source();
    runtime.handle({
      type: "start",
      readable: capture.readable,
      encodings,
      generation: GENERATION,
      track: encodings.some((each) => each.id === 1 || each.scale === true) ? "camera" : "screen",
      ...overrides,
    });
    return capture;
  };

  return {
    runtime,
    start,
    source,
    posted,
    logs,
    encoders: () => FakeEncoder.instances,
    encoder: (index = -1) => FakeEncoder.instances.at(index) as FakeEncoder,
    advance(ms: number) {
      now += ms;
      for (const [id, timer] of [...timers]) {
        if (timer.at <= now) {
          timers.delete(id);
          timer.callback();
        }
      }
    },
    timers,
    batches: () =>
      posted.flatMap(({ response }) => (response.type === "chunks" ? [response] : [])),
    errors: () =>
      posted.flatMap(({ response }) => (response.type === "error" ? [response.message] : [])),
  };
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** The frame headers of a posted batch, in record order. */
function framesOf(batch: EncodeResponse & { type: "chunks" }) {
  const read = readFrameBatch(batch.batch);
  expect(read).not.toBeNull();
  return (read?.records ?? []).map((record) => {
    const message = readFrameMessage(batch.batch, record.messageOffset, record.messageLength);
    expect(message).not.toBeNull();
    return message!.header;
  });
}

function captured(first: number, intervalUs: number, count: number, width = 1_280, height = 720) {
  return Array.from(
    { length: count },
    (_, index) => new FakeFrame(first + index * intervalUs, width, height),
  );
}

describe("starting", () => {
  it("configures one encoder per encoding, and the low one asks for software", () => {
    const h = harness();
    h.start();
    const [mainEncoder, lowEncoder] = h.encoders();
    expect(mainEncoder?.configs[0]).toMatchObject({
      codec: "avc1.640028",
      width: 1_280,
      height: 720,
      framerate: 30,
      bitrate: 2_500_000,
      hardwareAcceleration: "prefer-hardware",
      avc: { format: "annexb" },
    });
    expect(lowEncoder?.configs[0]).toMatchObject({
      codec: "avc1.64001e",
      width: 320,
      height: 180,
      framerate: 15,
      bitrate: 150_000,
      hardwareAcceleration: "prefer-software",
    });
  });

  it("feeds one capture to both encoders and closes every clone", async () => {
    const h = harness();
    const capture = h.start();
    const frame = new FakeFrame(0);
    await capture.feed(frame);
    expect(h.encoder(0).encoded).toHaveLength(1);
    expect(h.encoder(1).encoded).toHaveLength(1);
    // One copy per encoder, and the one the pacer keeps to repeat.
    expect(frame.cloneCount).toBe(3);
    // Each encoder's copy, and the capture frame itself, are closed.
    expect(h.encoder(0).encoded[0]?.frame.closed).toBe(true);
    expect(h.encoder(1).encoded[0]?.frame.closed).toBe(true);
    expect(frame.closed).toBe(true);
  });

  it("gives the low encoding every second frame of a 30 fps capture", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 4));
    expect(h.encoder(0).encoded).toHaveLength(4);
    expect(h.encoder(1).encoded).toHaveLength(2);
    expect(h.encoder(1).encoded.map(({ frame }) => frame.timestamp)).toEqual([0, 66_666]);
  });
});

describe("posting", () => {
  it("posts one batch per captured frame with every encoding's chunk", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 3));
    const batches = h.batches();
    expect(batches).toHaveLength(3);
    // The first and the third frame carry both encodings; the low one skips the second.
    expect(batches.map((batch) => batch.frames.map(({ encoding }) => encoding))).toEqual([
      [0, 1],
      [0],
      [0, 1],
    ]);
    for (const batch of batches) {
      expect(batch.stats.map(({ encoding }) => encoding)).toEqual([0, 1]);
    }
    const first = framesOf(batches[0]!);
    expect(first.map((header) => header.encoding)).toEqual([0, 1]);
    expect(first.map((header) => header.keyframe)).toEqual([true, true]);
    const secondMain = framesOf(batches[1]!);
    expect(secondMain.map((header) => header.keyframe)).toEqual([false]);
    expect(secondMain.map((header) => header.sequence)).toEqual([2]);
  });

  it("counts each encoding's own sequence and timestamp", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 4));
    const headers = h.batches().flatMap(framesOf);
    const mainFrames = headers.filter((header) => header.encoding === 0);
    const lowFrames = headers.filter((header) => header.encoding === 1);
    expect(mainFrames.map((header) => header.sequence)).toEqual([1, 2, 3, 4]);
    expect(mainFrames.map((header) => header.timestampUs)).toEqual([0, 33_333, 66_666, 99_999]);
    expect(lowFrames.map((header) => header.sequence)).toEqual([1, 2]);
    expect(lowFrames.map((header) => header.timestampUs)).toEqual([0, 66_666]);
  });

  it("carries the temporal layer from the encoder's metadata", async () => {
    const h = harness();
    const capture = h.start();
    h.encoder(1).auto = false;
    h.encoder(0).auto = false;
    await capture.feed(new FakeFrame(0, 1_280, 720));
    h.encoder(0).emit("key", 0);
    h.encoder(1).emit("key", 0, { svc: { temporalLayerId: 1 } } as EncodedVideoChunkMetadata);
    // The outputs arrive after the frame's flush: the next frame posts them.
    await capture.feed(new FakeFrame(33_333, 1_280, 720));
    const headers = h.batches().flatMap(framesOf);
    expect(headers.find((header) => header.encoding === 1)?.temporal).toBe(1);
    expect(headers.find((header) => header.encoding === 0)?.temporal).toBe(0);
  });

  it("drops only the encoding whose encoder is behind", async () => {
    const h = harness();
    const capture = h.start();
    h.encoder(0).encodeQueueSize = MAX_ENCODE_QUEUE + 1;
    await capture.feed(new FakeFrame(0));
    expect(h.encoder(0).encoded).toHaveLength(0);
    expect(h.encoder(1).encoded).toHaveLength(1);
    expect(h.batches()[0]?.stats.find(({ encoding }) => encoding === 0)?.droppedQueue).toBe(1);
  });
});

describe("targets and keyframes", () => {
  it("reconfigures only the named encoding", () => {
    const h = harness();
    h.start();
    h.runtime.handle(targets({
      encoding: 1,
      bitrateBps: 100_000,
      fps: 15,
      size: { width: 320, height: 180 },
      choice: LOW,
    }));
    expect(h.encoder(0).configs).toHaveLength(1);
    expect(h.encoder(1).configs).toHaveLength(1);
    h.advance(MIN_RECONFIGURE_MS);
    expect(h.encoder(0).configs).toHaveLength(1);
    expect(h.encoder(1).configs.at(-1)).toMatchObject({ bitrate: 100_000 });
  });

  it("turns the next frame of the named encoding into a keyframe", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 2));
    h.runtime.handle({ type: "keyframe", encoding: 1 });
    await capture.feed(new FakeFrame(66_666));
    const batches = h.batches();
    const last = framesOf(batches.at(-1)!);
    expect(last.find((header) => header.encoding === 1)?.keyframe).toBe(true);
  });

  it("waits out the reconfigure interval for a bitrate-only change, per encoding", () => {
    const h = harness();
    h.start();
    h.runtime.handle(targets({ encoding: 0, bitrateBps: 2_000_000 }));
    h.runtime.handle(targets({
      encoding: 1,
      bitrateBps: 120_000,
      fps: 15,
      size: { width: 320, height: 180 },
      choice: LOW,
    }));
    expect(h.encoder(0).configs).toHaveLength(1);
    expect(h.encoder(1).configs).toHaveLength(1);
    h.advance(MIN_RECONFIGURE_MS);
    expect(h.encoder(0).configs.at(-1)).toMatchObject({ bitrate: 2_000_000 });
    expect(h.encoder(1).configs.at(-1)).toMatchObject({ bitrate: 120_000 });
  });
});

describe("a new source", () => {
  it("rebases every encoding's timestamps and makes its next frame a keyframe", async () => {
    const h = harness();
    const first = h.start();
    await first.feed(...captured(1_000_000, 33_333, 2));
    const replacement = h.source();
    h.runtime.handle({ type: "source", readable: replacement.readable });
    await replacement.feed(new FakeFrame(1_000, 1_280, 720));
    const last = framesOf(h.batches().at(-1)!);
    expect(last.every((header) => header.keyframe)).toBe(true);
    expect(last.find((header) => header.encoding === 0)?.timestampUs).toBeGreaterThan(1_000_000);
  });
});

describe("camera shape from the frame", () => {
  it("takes a camera's shape from a portrait frame under a landscape configured size", async () => {
    const h = harness();
    const capture = h.start([main({ size: { width: 640, height: 360 } }), low()]);
    await capture.feed(new FakeFrame(0, 360, 640));
    expect(h.encoder(0).configs.at(-1)).toMatchObject({ width: 360, height: 640 });
    expect(h.encoder(1).configs.at(-1)).toMatchObject({ width: 180, height: 320 });
    expect(h.encoder(0).encoded[0]?.frame).toMatchObject({ displayWidth: 360, displayHeight: 640 });
    const lowFrame = h.encoder(1).encoded[0]?.frame as FakeScaledFrame;
    expect(lowFrame.canvas).toBeInstanceOf(FakeCanvas);
    const canvas = lowFrame.canvas as FakeCanvas;
    expect(canvas.fills).toEqual([]);
    expect(canvas.drawn[0]).toMatchObject({ x: 0, y: 0, width: 180, height: 320 });
  });

  it("takes a landscape frame's shape under a portrait configured size", async () => {
    const h = harness();
    const capture = h.start([main({ size: { width: 360, height: 640 } }), low()]);
    await capture.feed(new FakeFrame(0, 640, 360));
    expect(h.encoder(0).configs.at(-1)).toMatchObject({ width: 640, height: 360 });
    expect(h.encoder(1).configs.at(-1)).toMatchObject({ width: 320, height: 180 });
  });

  it("turns for a stable new shape and skips a single odd frame", async () => {
    const h = harness();
    const capture = h.start([main({ size: { width: 640, height: 360 } }), low()]);
    await capture.feed(new FakeFrame(0, 360, 640));
    const mainConfigs = h.encoder(0).configs.length;
    // One landscape frame is not a turn yet.
    await capture.feed(new FakeFrame(33_333, 640, 360));
    expect(h.encoder(0).configs).toHaveLength(mainConfigs);
    await capture.feed(new FakeFrame(66_666, 360, 640));
    expect(h.encoder(0).configs).toHaveLength(mainConfigs);
    // Two stable landscape frames turn both encodings, with a keyframe.
    await capture.feed(new FakeFrame(99_999, 640, 360));
    expect(h.encoder(0).configs.at(-1)).toMatchObject({ width: 360, height: 640 });
    await capture.feed(new FakeFrame(133_332, 640, 360));
    expect(h.encoder(0).configs.at(-1)).toMatchObject({ width: 640, height: 360 });
    expect(h.encoder(1).configs.at(-1)).toMatchObject({ width: 320, height: 180 });
    expect(h.encoder(0).encoded.at(-1)?.options).toEqual({ keyFrame: true });
  });

  it("never leaves bars on a cover-scaled camera frame", async () => {
    const h = harness();
    const capture = h.start([low({ size: { width: 320, height: 180 } })]);
    await capture.feed(new FakeFrame(0, 360, 640));
    const lowFrame = h.encoder().encoded[0]?.frame as FakeScaledFrame;
    const canvas = lowFrame.canvas as FakeCanvas;
    expect(canvas.fills).toEqual([]);
    expect(canvas.drawn[0]).toMatchObject({ x: 0, y: 0, width: 180, height: 320 });
  });
});

describe("scaling", () => {
  it("scales the low encoding with the canvas path and logs it once", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 2));
    const lowFrame = h.encoder(1).encoded[0]?.frame as FakeScaledFrame;
    expect(lowFrame.canvas).toBeInstanceOf(FakeCanvas);
    expect((lowFrame.canvas as FakeCanvas).width).toBe(320);
    expect((lowFrame.canvas as FakeCanvas).height).toBe(180);
    expect(h.logs.filter((line) => line.startsWith("camera low:"))).toHaveLength(1);
  });

  it("draws a turned or mirrored camera frame upright, also at the wanted size", async () => {
    const h = harness();
    const size = { width: 720, height: 1_280 };
    const capture = h.start([main({ size })]);
    const upright = new FakeFrame(0, 720, 1_280);
    const sideways = Object.assign(new FakeFrame(33_333, 720, 1_280), { rotation: 90, flip: false });
    const mirrored = Object.assign(new FakeFrame(66_666, 720, 1_280), { rotation: 0, flip: true });
    await capture.feed(upright, sideways, mirrored);
    const sent = h.encoder().encoded.map(({ frame }) => frame);
    expect(sent.map((frame) => (frame as FakeScaledFrame).canvas instanceof FakeCanvas)).toEqual([false, true, true]);
    expect([sent[1]?.displayWidth, sent[1]?.displayHeight]).toEqual([720, 1_280]);
    expect(sideways.closed).toBe(true);
  });

  it("logs a screen's fallback with the delivered and the wanted size", async () => {
    const h = harness();
    const encoding = main({ id: 0, scale: false, size: { width: 1_280, height: 720 } });
    const capture = h.start([encoding]);
    await capture.feed(new FakeFrame(0, 1_920, 1_080));
    expect(h.logs).toContain("screen fallback: canvas scaling 1920x1080 -> 1280x720");
  });
});

describe("pacing", () => {
  /** A screen at 60 fps, without a camera's periodic keyframe. */
  const screen60 = () => main({ fps: 60, keyframeIntervalMs: undefined });
  const timestamps = (h: ReturnType<typeof harness>) =>
    h.encoder().encoded.map(({ frame }) => frame.timestamp);

  it("holds a frame that comes too soon for its slot instead of dropping it", async () => {
    const h = harness();
    const capture = h.start([screen60()]);
    await capture.feed(new FakeFrame(0), new FakeFrame(4_000));
    expect(timestamps(h)).toEqual([0]);
    h.advance(15);
    // The waiting frame is encoded in its slot, moved on to it: no two frames in one interval.
    expect(timestamps(h)).toHaveLength(2);
    expect(timestamps(h)[1]).toBeGreaterThanOrEqual(Math.round((1_000_000 / 60) * 0.85));
    expect(h.encoder().encoded[1]?.frame.closed).toBe(true);
  });

  it("encodes only the newest of the frames that wait for one slot", async () => {
    const h = harness();
    const capture = h.start([screen60()]);
    await capture.feed(new FakeFrame(0), new FakeFrame(3_000), new FakeFrame(9_000));
    h.advance(15);
    expect(timestamps(h)).toHaveLength(2);
    // The slot's frame is made from the newest capture, moved on to the slot.
    const slotFrame = h.encoder().encoded[1]?.frame as FakeScaledFrame;
    expect((slotFrame.canvas as FakeFrame).timestamp).toBe(9_000);
    expect(h.batches().at(-1)?.stats[0]).toMatchObject({ repeated: 0 });
  });

  it("repeats the last frame at the frame rate while the source is briefly still, then once a second", async () => {
    const h = harness();
    const capture = h.start([main({ fps: 10, keyframeIntervalMs: undefined })]);
    await capture.feed(new FakeFrame(0));
    for (let step = 0; step < IDLE_FULL_RATE_MS / 100; step += 1) h.advance(100);
    const atFullRate = h.encoder().encoded.length;
    // The first frame and one repeat per 100 ms interval of the first second.
    expect(atFullRate).toBe(1 + IDLE_FULL_RATE_MS / 100);
    for (let step = 0; step < 30; step += 1) h.advance(100);
    // Three more seconds of a still source: one repeat a second.
    expect(h.encoder().encoded.length - atFullRate).toBe(3_000 / IDLE_REPEAT_MS);
    const stamps = timestamps(h);
    expect(stamps.every((stamp, index) => index === 0 || stamp > stamps[index - 1]!)).toBe(true);
    const repeated = h.batches().reduce((total, batch) => total + (batch.stats[0]?.repeated ?? 0), 0);
    expect(repeated).toBe(h.encoder().encoded.length - 1);
  });

  it("never encodes two frames inside one interval, captured or repeated", async () => {
    const h = harness();
    const capture = h.start([screen60()]);
    const interval = 1_000_000 / 60;
    // An uneven capture: bunched frames, then a gap.
    for (const [at, ms] of [[0, 0], [2_000, 2], [5_000, 3], [40_000, 35], [41_000, 1], [90_000, 49]] as const) {
      h.advance(ms);
      await capture.feed(new FakeFrame(at));
    }
    h.advance(20);
    const stamps = timestamps(h);
    for (let index = 1; index < stamps.length; index += 1) {
      expect(stamps[index]! - stamps[index - 1]!).toBeGreaterThanOrEqual(Math.floor(interval * 0.85));
    }
    expect(stamps.length).toBeGreaterThan(3);
  });

  it("serves a keyframe request on a still screen from the last frame", async () => {
    const h = harness();
    const capture = h.start([main({ fps: 30, keyframeIntervalMs: undefined })]);
    await capture.feed(new FakeFrame(0));
    // Long still: the pace is down to one repeat a second.
    for (let step = 0; step < 25; step += 1) h.advance(100);
    const before = h.encoder().encoded.length;
    h.runtime.handle({ type: "keyframe", encoding: 0 });
    h.advance(0);
    expect(h.encoder().encoded).toHaveLength(before + 1);
    expect(h.encoder().encoded.at(-1)?.options).toEqual({ keyFrame: true });
  });

  it("keeps encoding when the source changes size mid-share", async () => {
    const h = harness();
    const capture = h.start([main({ scale: false, keyframeIntervalMs: undefined })]);
    await capture.feed(new FakeFrame(0, 1_280, 720));
    h.advance(34);
    await capture.feed(new FakeFrame(34_000, 900, 600), new FakeFrame(68_000, 900, 600));
    const sizes = h.encoder().encoded.map(({ frame }) => `${frame.displayWidth}x${frame.displayHeight}`);
    expect(sizes.every((size) => size === "1280x720")).toBe(true);
    expect(h.encoder().encoded.some(({ frame }) => frame.timestamp === 68_000)).toBe(true);
    expect(h.errors()).toEqual([]);
  });

  it("closes the frame it keeps when the share stops", async () => {
    const h = harness();
    const capture = h.start([screen60()]);
    const frame = new FakeFrame(0);
    await capture.feed(frame);
    h.runtime.handle({ type: "stop" });
    expect(h.timers.size).toBe(0);
    h.advance(1_000);
    expect(h.encoder().encoded).toHaveLength(1);
  });
});

describe("ending", () => {
  it("closes every encoder and posts nothing after stop", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    const posted = h.posted.length;
    h.runtime.handle({ type: "stop" });
    expect(h.encoders().every((encoder) => encoder.state === "closed")).toBe(true);
    expect(h.posted).toHaveLength(posted);
    expect(capture.cancelled).toBe(true);
  });

  it("starts again cleanly with new encoders", async () => {
    const h = harness();
    const first = h.start();
    await first.feed(new FakeFrame(0));
    const old = [...h.encoders()];
    const second = h.start([main({ size: { width: 1_920, height: 1_080 } })]);
    expect(old.every((encoder) => encoder.state === "closed")).toBe(true);
    await second.feed(new FakeFrame(0, 1_920, 1_080));
    expect(h.encoders().length).toBe(3);
    expect(h.encoder().encoded).toHaveLength(1);
  });
});

describe("the batch a chunk carries", () => {
  it("is a valid M4 batch with the frame headers behind it", () => {
    const batch = encodeFrameBatch(0, [
      { subscription: 0, message: new ArrayBuffer(FRAME_HEADER_BYTES) },
    ]);
    expect(readFrameBatch(batch)?.records).toHaveLength(1);
  });
});
