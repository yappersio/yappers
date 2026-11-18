import { describe, expect, it } from "vitest";

import { FRAME_HEADER_BYTES, readFrameMessage } from "../../bridge/screenShareFrame";

import {
  createEncodeRuntime,
  MAX_ENCODE_QUEUE,
  MIN_RECONFIGURE_MS,
  type EncodeRequest,
  type EncodeResponse,
  type EncodeStart,
  type EncodeTargets,
} from "./encodeRuntime";
import type { EncoderChoice } from "./screenSharePresets";

// A worker scope with fakes for what WebCodecs would do, and a manual clock and timers: the runtime
// reads frames from a stream the test feeds and posts what the test then reads.

class FakeFrame {
  closed = false;
  constructor(
    readonly timestamp: number,
    readonly displayWidth = 1_920,
    readonly displayHeight = 1_080,
  ) {}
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
  constructor(readonly init: VideoEncoderInit) {
    FakeEncoder.instances.push(this);
  }
  configure(config: VideoEncoderConfig) {
    this.configs.push(config);
    this.state = "configured";
  }
  encode(frame: FakeFrame, options?: VideoEncoderEncodeOptions) {
    this.encoded.push({ frame, options });
  }
  close() {
    this.state = "closed";
  }
  /** The encoder outputs a chunk. */
  emit(type: "key" | "delta", timestamp: number, bytes: number[] = [1, 2, 3]) {
    this.init.output(
      {
        type,
        timestamp,
        byteLength: bytes.length,
        copyTo: (destination: Uint8Array) => destination.set(bytes),
      } as unknown as EncodedVideoChunk,
      {},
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
    readonly canvas: FakeCanvas,
    init: { timestamp: number },
  ) {
    super(init.timestamp, canvas.width, canvas.height);
  }
}

const H264: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.640028",
  hardwareAcceleration: "prefer-hardware",
};

const GENERATION = 2n ** 64n - 3n;

/** A targets request: what the encoder starts with, unless a field says otherwise. */
function targets(change: Partial<EncodeTargets>): EncodeRequest {
  return {
    type: "targets",
    bitrateBps: 2_500_000,
    fps: 30,
    size: { width: 1_920, height: 1_080 },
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
  const runtime = createEncodeRuntime({
    postMessage: (response, transfer) => posted.push({ response, transfer }),
    VideoEncoder: FakeEncoder as unknown as new (init: VideoEncoderInit) => VideoEncoder,
    VideoFrame: FakeScaledFrame as unknown as new (
      source: OffscreenCanvas,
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
      /** Puts frames in the stream, without letting the runtime read them yet. */
      push: (...frames: FakeFrame[]) => {
        for (const frame of frames) controller.enqueue(frame);
      },
      feed: async (...frames: FakeFrame[]) => {
        for (const frame of frames) controller.enqueue(frame);
        await settle();
      },
      end: async () => {
        controller.close();
        await settle();
      },
      fail: async (error: Error) => {
        controller.error(error);
        await settle();
      },
      get cancelled() {
        return cancelled;
      },
    };
  }

  const start = (overrides: Partial<EncodeStart> = {}) => {
    const capture = source();
    runtime.handle({
      type: "start",
      readable: capture.readable,
      choice: H264,
      size: { width: 1_920, height: 1_080 },
      fps: 30,
      bitrateBps: 2_500_000,
      generation: GENERATION,
      track: "screen",
      encoding: 0,
      ...overrides,
    });
    return capture;
  };

  return {
    runtime,
    start,
    source,
    posted,
    encoder: () => FakeEncoder.instances.at(-1) as FakeEncoder,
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
    chunks: () =>
      posted.flatMap(({ response }) => (response.type === "chunk" ? [response] : [])),
    errors: () =>
      posted.flatMap(({ response }) => (response.type === "error" ? [response.message] : [])),
  };
}

/** Lets the runtime's stream reads run. */
async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** A captured frame every `intervalUs` microseconds from `first`, `count` of them. */
function captured(first: number, intervalUs: number, count: number): FakeFrame[] {
  return Array.from({ length: count }, (_, index) => new FakeFrame(first + index * intervalUs));
}

describe("starting", () => {
  it("configures the encoder for real time, at a variable bitrate, as Annex B", () => {
    const h = harness();
    h.start();
    expect(h.encoder().configs).toEqual([
      {
        codec: "avc1.640028",
        width: 1_920,
        height: 1_080,
        framerate: 30,
        bitrate: 2_500_000,
        bitrateMode: "variable",
        latencyMode: "realtime",
        hardwareAcceleration: "prefer-hardware",
        avc: { format: "annexb" },
      },
    ]);
  });

  it("encodes the first frame as a keyframe, the ones after it not", async () => {
    const h = harness();
    const capture = h.start();
    const frames = captured(0, 33_333, 3);
    await capture.feed(...frames);
    expect(h.encoder().encoded.map(({ options }) => options?.keyFrame ?? false)).toEqual([
      true,
      false,
      false,
    ]);
    // A frame is closed once it is encoded.
    expect(frames.every((frame) => frame.closed)).toBe(true);
  });

  it("restarts cleanly when started again", async () => {
    const h = harness();
    const first = h.start();
    const firstEncoder = h.encoder();
    const second = h.start({ generation: 9n });
    expect(firstEncoder.state).toBe("closed");
    expect(first.cancelled).toBe(true);
    await second.feed(new FakeFrame(0));
    expect(h.encoder()).not.toBe(firstEncoder);
    expect(h.encoder().encoded).toHaveLength(1);
    h.encoder().emit("key", 0);
    const message = h.chunks()[0]?.message as ArrayBuffer;
    expect(readFrameMessage(message)?.header.generation).toBe(9n);
    expect(readFrameMessage(message)?.header.sequence).toBe(1);
  });

  it("reports an encoder that will not start, once", () => {
    const h = harness();
    const original = FakeEncoder.prototype.configure;
    FakeEncoder.prototype.configure = () => {
      throw new TypeError("unsupported config");
    };
    try {
      h.start();
    } finally {
      FakeEncoder.prototype.configure = original;
    }
    expect(h.errors()).toEqual(["unsupported config"]);
  });
});

describe("the frames it posts", () => {
  it("carries a header and the encoded bytes in one transferred buffer", async () => {
    const h = harness();
    const capture = h.start({ choice: { ...H264, codec: "vp8", codecString: "vp8" } });
    await capture.feed(new FakeFrame(1_000));
    h.encoder().emit("key", 1_000, [9, 8, 7, 6]);
    h.encoder().emit("delta", 34_333, [5]);

    const [first, second] = h.chunks();
    expect(first?.keyframe).toBe(true);
    expect(second?.keyframe).toBe(false);
    expect([first?.sequence, second?.sequence]).toEqual([1, 2]);
    const message = first?.message as ArrayBuffer;
    expect(message.byteLength).toBe(FRAME_HEADER_BYTES + 4);
    expect(readFrameMessage(message)?.header).toEqual({
      keyframe: true,
      codec: "vp8",
      track: "screen",
      encoding: 0,
      temporal: 0,
      generation: GENERATION,
      sequence: 1,
      timestampUs: 1_000,
      captureUnixUs: 0,
    });
    expect([...new Uint8Array(message, FRAME_HEADER_BYTES)]).toEqual([9, 8, 7, 6]);
    expect(h.posted[0]?.transfer).toEqual([message]);
  });

  it("keeps the timestamps strictly increasing", async () => {
    const h = harness();
    h.start();
    h.encoder().emit("key", 50_000);
    h.encoder().emit("delta", 50_000);
    h.encoder().emit("delta", 10_000);
    const timestamps = h
      .chunks()
      .map((chunk) => readFrameMessage(chunk.message)?.header.timestampUs);
    expect(timestamps).toEqual([50_000, 50_001, 50_002]);
  });
});

describe("the frame rate", () => {
  it("holds 30 fps by skipping frames of a 60 fps capture, and closes them all", async () => {
    const h = harness();
    const capture = h.start({ fps: 30 });
    const frames = captured(0, 16_667, 60);
    await capture.feed(...frames);
    expect(h.encoder().encoded.length).toBeGreaterThanOrEqual(29);
    expect(h.encoder().encoded.length).toBeLessThanOrEqual(31);
    expect(frames.every((frame) => frame.closed)).toBe(true);
  });

  it("keeps every frame of a capture at the frame rate, jitter and all", async () => {
    const h = harness();
    const capture = h.start({ fps: 30 });
    await capture.feed(new FakeFrame(0), new FakeFrame(31_000), new FakeFrame(66_000));
    expect(h.encoder().encoded).toHaveLength(3);
  });

  it("follows a lower frame rate at once, without reconfiguring the encoder", async () => {
    const h = harness();
    const capture = h.start({ fps: 30 });
    await capture.feed(...captured(0, 33_333, 4));
    const before = h.encoder().encoded.length;
    h.runtime.handle(targets({ fps: 15 }));
    await capture.feed(...captured(200_000, 33_333, 8));
    expect(h.encoder().encoded.length - before).toBe(4);
    expect(h.encoder().configs).toHaveLength(1);
  });

  it("drops a frame while the encoder is behind, and stays healthy", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    h.encoder().encodeQueueSize = MAX_ENCODE_QUEUE + 1;
    const late = new FakeFrame(33_333);
    await capture.feed(late);
    expect(h.encoder().encoded).toHaveLength(1);
    expect(late.closed).toBe(true);
    h.encoder().encodeQueueSize = 0;
    await capture.feed(new FakeFrame(66_666));
    expect(h.encoder().encoded).toHaveLength(2);
    expect(h.errors()).toEqual([]);
  });
});

describe("keyframes", () => {
  it("makes the next frame a keyframe when asked, and only that one", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(...captured(0, 33_333, 2));
    h.runtime.handle({ type: "keyframe" });
    await capture.feed(...captured(100_000, 33_333, 2));
    expect(h.encoder().encoded.map(({ options }) => options?.keyFrame ?? false)).toEqual([
      true,
      false,
      true,
      false,
    ]);
  });

  it("makes a camera's keyframe every interval of its own clock, and none in between", async () => {
    const h = harness();
    const capture = h.start({ keyframeIntervalMs: 100 });
    await capture.feed(...captured(0, 33_334, 7));
    expect(h.encoder().encoded.map(({ options }) => options?.keyFrame ?? false)).toEqual([
      true,
      false,
      false,
      true,
      false,
      false,
      true,
    ]);
  });
});

describe("the targets", () => {
  it("applies a bitrate change at once when the last configuration is old enough", () => {
    const h = harness();
    h.start();
    h.advance(MIN_RECONFIGURE_MS);
    h.runtime.handle(targets({ bitrateBps: 1_700_000 }));
    expect(h.encoder().configs).toHaveLength(2);
    expect(h.encoder().configs[1]).toMatchObject({ bitrate: 1_700_000, width: 1_920 });
  });

  it("holds bitrate changes to one every five seconds, then applies the newest", () => {
    const h = harness();
    h.start();
    h.advance(1_000);
    h.runtime.handle(targets({ bitrateBps: 2_000_000 }));
    h.runtime.handle(targets({ bitrateBps: 1_800_000 }));
    h.runtime.handle(targets({ bitrateBps: 1_600_000 }));
    expect(h.encoder().configs).toHaveLength(1);
    expect(h.timers.size).toBe(1);

    h.advance(MIN_RECONFIGURE_MS - 1_000 - 1);
    expect(h.encoder().configs).toHaveLength(1);
    h.advance(1);
    expect(h.encoder().configs).toHaveLength(2);
    expect(h.encoder().configs[1]?.bitrate).toBe(1_600_000);
    expect(h.timers.size).toBe(0);
  });

  it("asks for nothing when the targets are what the encoder has", () => {
    const h = harness();
    h.start();
    h.advance(MIN_RECONFIGURE_MS);
    h.runtime.handle(targets({}));
    expect(h.encoder().configs).toHaveLength(1);
    expect(h.timers.size).toBe(0);
  });

  it("cancels a pending lower bitrate and frame rate when the current targets return", async () => {
    const h = harness();
    const capture = h.start();
    h.advance(1_000);
    h.runtime.handle(targets({ bitrateBps: 1_000_000, fps: 15 }));
    expect(h.timers.size).toBe(1);
    h.runtime.handle(targets({}));
    expect(h.timers.size).toBe(0);
    h.advance(MIN_RECONFIGURE_MS * 2);
    expect(h.encoder().configs).toHaveLength(1);
    await capture.feed(...captured(0, 33_333, 30));
    expect(h.encoder().encoded).toHaveLength(30);
  });

  it("reconfigures at once for a new size, and the next frame is a keyframe", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    h.advance(100);
    h.runtime.handle(targets({ bitrateBps: 1_500_000, size: { width: 1_280, height: 720 } }));
    expect(h.encoder().configs[1]).toMatchObject({ width: 1_280, height: 720, bitrate: 1_500_000 });
    await capture.feed(new FakeFrame(100_000, 1_280, 720));
    expect(h.encoder().encoded[1]?.options).toEqual({ keyFrame: true });
  });

  it("reconfigures at once for another level of the codec, with a keyframe next", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    h.advance(100);
    const level51: EncoderChoice = { ...H264, codecString: "avc1.640033" };
    h.runtime.handle(targets({ choice: level51 }));
    expect(h.encoder().configs[1]).toMatchObject({ codec: "avc1.640033", width: 1_920 });
    await capture.feed(new FakeFrame(100_000));
    expect(h.encoder().encoded[1]?.options).toEqual({ keyFrame: true });
    // The same encoder again changes nothing.
    h.advance(MIN_RECONFIGURE_MS);
    h.runtime.handle(targets({ choice: level51 }));
    expect(h.encoder().configs).toHaveLength(2);
  });

  it("does not let a bitrate change held for later undo a new size", () => {
    const h = harness();
    h.start();
    h.advance(1_000);
    h.runtime.handle(targets({ bitrateBps: 2_000_000 }));
    h.runtime.handle(targets({ bitrateBps: 1_500_000, size: { width: 1_280, height: 720 } }));
    expect(h.timers.size).toBe(0);
    h.advance(MIN_RECONFIGURE_MS * 2);
    expect(h.encoder().configs).toHaveLength(2);
    expect(h.encoder().configs[1]).toMatchObject({ width: 1_280, bitrate: 1_500_000 });
  });
});

describe("a frame of another size", () => {
  it.each([
    { source: [720, 1280], target: [640, 360], expected: [218.75, 0, 202.5, 360] },
    { source: [1280, 720], target: [360, 640], expected: [0, 218.75, 360, 202.5] },
    { source: [1920, 1080], target: [640, 360], expected: [0, 0, 640, 360] },
  ])("fits $source into $target without stretching or cropping", async ({ source, target, expected }) => {
    const h = harness();
    const capture = h.start({ size: { width: target[0]!, height: target[1]! } });
    const frame = new FakeFrame(0, source[0]!, source[1]!);
    await capture.feed(frame);
    const canvas = (h.encoder().encoded[0]!.frame as FakeScaledFrame).canvas;
    expect(canvas.drawn).toEqual([{ frame, x: expected[0], y: expected[1], width: expected[2], height: expected[3] }]);
    expect(canvas.fills).toEqual([{ color: "#000", x: 0, y: 0, width: target[0], height: target[1] }]);
  });
  it("is scaled to the configured size before it is encoded, and both are closed", async () => {
    const h = harness();
    const capture = h.start({ size: { width: 1_280, height: 720 } });
    const big = new FakeFrame(0, 1_920, 1_080);
    await capture.feed(big);
    const [encoded] = h.encoder().encoded;
    expect(encoded?.frame).toBeInstanceOf(FakeScaledFrame);
    expect(encoded?.frame.displayWidth).toBe(1_280);
    expect(encoded?.frame.displayHeight).toBe(720);
    expect(encoded?.frame.timestamp).toBe(0);
    expect(encoded?.frame.closed).toBe(true);
    expect(big.closed).toBe(true);
  });

  it("is encoded as it is when it already fits", async () => {
    const h = harness();
    const capture = h.start();
    const frame = new FakeFrame(0);
    await capture.feed(frame);
    expect(h.encoder().encoded[0]?.frame).toBe(frame);
  });
});

describe("a new source", () => {
  it("replaces the old one, starts with a keyframe and keeps the timestamps rising", async () => {
    const h = harness();
    const first = h.start();
    await first.feed(...captured(5_000_000, 33_333, 2));
    h.encoder().emit("key", 5_000_000);
    h.encoder().emit("delta", 5_033_333);

    const second = h.source();
    h.runtime.handle({ type: "source", readable: second.readable });
    expect(first.cancelled).toBe(true);
    // The new track's clock starts near zero.
    await second.feed(new FakeFrame(200), new FakeFrame(33_533));
    const encoded = h.encoder().encoded;
    expect(encoded).toHaveLength(4);
    expect(encoded[2]?.options).toEqual({ keyFrame: true });
    expect(encoded[3]?.options).toBeUndefined();

    h.encoder().emit("key", 200);
    h.encoder().emit("delta", 33_533);
    const timestamps = h
      .chunks()
      .map((chunk) => readFrameMessage(chunk.message)?.header.timestampUs ?? 0);
    expect(timestamps).toHaveLength(4);
    for (let index = 1; index < timestamps.length; index += 1) {
      expect(timestamps[index]).toBeGreaterThan(timestamps[index - 1] as number);
    }
    // The chain of sequence numbers goes on.
    expect(h.chunks().map((chunk) => chunk.sequence)).toEqual([1, 2, 3, 4]);
  });

  it("closes a frame the old source delivers after it was replaced", async () => {
    const h = harness();
    const first = h.start();
    await settle();
    // The frame is delivered to a read that is under way as the source is replaced.
    const straggler = new FakeFrame(0);
    first.push(straggler);
    const second = h.source();
    h.runtime.handle({ type: "source", readable: second.readable });
    await settle();
    expect(h.encoder().encoded).toHaveLength(0);
    expect(straggler.closed).toBe(true);
  });
});

describe("stopping", () => {
  it("closes the encoder, cancels the capture and posts nothing more", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    const encoder = h.encoder();
    h.runtime.handle({ type: "stop" });
    await settle();
    expect(encoder.state).toBe("closed");
    expect(capture.cancelled).toBe(true);
    encoder.emit("key", 0);
    encoder.init.error(new DOMException("late", "EncodingError"));
    expect(h.posted).toHaveLength(0);
  });

  it("drops a bitrate change that was waiting", () => {
    const h = harness();
    h.start();
    h.advance(1_000);
    h.runtime.handle(targets({ bitrateBps: 1_000_000 }));
    expect(h.timers.size).toBe(1);
    h.runtime.handle({ type: "stop" });
    expect(h.timers.size).toBe(0);
  });

  it("ignores requests before a start and after a stop", () => {
    const h = harness();
    h.runtime.handle({ type: "keyframe" });
    h.runtime.handle(targets({ bitrateBps: 1, size: { width: 2, height: 2 } }));
    h.runtime.handle({ type: "source", readable: h.source().readable });
    h.runtime.handle({ type: "stop" });
    expect(FakeEncoder.instances).toHaveLength(0);
    expect(h.posted).toHaveLength(0);
  });
});

describe("failures", () => {
  it("reports an encoder error once and stops", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    const encoder = h.encoder();
    encoder.init.error(new DOMException("hardware encoder lost", "EncodingError"));
    encoder.init.error(new DOMException("again", "EncodingError"));
    expect(h.errors()).toEqual(["hardware encoder lost"]);
    expect(encoder.state).toBe("closed");
    await settle();
    expect(capture.cancelled).toBe(true);
  });

  it("reports a capture that fails", async () => {
    const h = harness();
    const capture = h.start();
    await capture.fail(new Error("capture died"));
    expect(h.errors()).toEqual(["capture died"]);
    expect(h.encoder().state).toBe("closed");
  });

  it("takes the end of the capture as no failure", async () => {
    const h = harness();
    const capture = h.start();
    await capture.feed(new FakeFrame(0));
    await capture.end();
    expect(h.errors()).toEqual([]);
    expect(h.encoder().state).toBe("configured");
  });

  it("reports an encode call that throws", async () => {
    const h = harness();
    const capture = h.start();
    h.encoder().encode = () => {
      throw new DOMException("closed codec", "InvalidStateError");
    };
    const frame = new FakeFrame(0);
    await capture.feed(frame);
    expect(h.errors()).toEqual(["closed codec"]);
    expect(frame.closed).toBe(true);
  });
});
