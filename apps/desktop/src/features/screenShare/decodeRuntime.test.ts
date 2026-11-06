import { describe, expect, it } from "vitest";

import {
  createDecodeRuntime,
  FAILURE_WINDOW_MS,
  KEYFRAME_REQUEST_INTERVAL_MS,
  MAX_DECODE_QUEUE,
  QUEUE_REPORT_INTERVAL_MS,
  type DecodeConfigure,
  type DecodeResponse,
  type DecodeScope,
} from "./decodeRuntime";

// A worker scope with fakes for what WebCodecs would do and a manual clock: the test feeds frames
// and reads what the runtime decodes, draws and posts.

class FakeFrame {
  closed = false;
  constructor(
    readonly displayWidth: number,
    readonly displayHeight: number,
  ) {}
  close() {
    this.closed = true;
  }
}

class FakeDecoder {
  static instances: FakeDecoder[] = [];
  static supported: Promise<{ supported: boolean }> = Promise.resolve({ supported: true });
  static asked: VideoDecoderConfig[] = [];
  static construct: (() => void) | null = null;
  static isConfigSupported(config: VideoDecoderConfig) {
    FakeDecoder.asked.push(config);
    return FakeDecoder.supported;
  }
  state: "unconfigured" | "configured" | "closed" = "unconfigured";
  decodeQueueSize = 0;
  configs: VideoDecoderConfig[] = [];
  decoded: Array<{ type: string; timestamp: number; bytes: number[] }> = [];
  resets = 0;
  throwOnDecode = false;
  constructor(readonly init: VideoDecoderInit) {
    FakeDecoder.construct?.();
    FakeDecoder.instances.push(this);
  }
  configure(config: VideoDecoderConfig) {
    this.configs.push(config);
    this.state = "configured";
  }
  decode(chunk: { init: { type: string; timestamp: number; data: Uint8Array } }) {
    if (this.throwOnDecode) throw new DOMException("closed codec", "InvalidStateError");
    this.decoded.push({
      type: chunk.init.type,
      timestamp: chunk.init.timestamp,
      bytes: [...chunk.init.data],
    });
  }
  reset() {
    this.resets += 1;
    this.state = "unconfigured";
  }
  close() {
    this.state = "closed";
  }
  output(frame: FakeFrame) {
    this.init.output(frame as unknown as VideoFrame);
  }
  fail() {
    this.init.error(new DOMException("decoder failed", "EncodingError"));
  }
}

class FakeChunk {
  constructor(readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
}

class FakeCanvas {
  width = 0;
  height = 0;
  drawn: unknown[] = [];
  options: unknown;
  getContext(_kind: string, options: unknown) {
    this.options = options;
    return { drawImage: (source: unknown) => this.drawn.push(source) };
  }
}

const H264: DecodeConfigure = {
  generation: "77",
  codec: "h264_annexb",
  width: 1_920,
  height: 1_080,
  fps: 30,
};

function harness() {
  FakeDecoder.instances = [];
  FakeDecoder.asked = [];
  FakeDecoder.supported = Promise.resolve({ supported: true });
  FakeDecoder.construct = null;
  let now = 0;
  const intervals = new Map<number, { every: number; callback: () => void }>();
  let nextInterval = 1;
  const posted: DecodeResponse[] = [];
  const runtime = createDecodeRuntime({
    postMessage: (message) => posted.push(message),
    VideoDecoder: FakeDecoder as unknown as DecodeScope["VideoDecoder"],
    EncodedVideoChunk: FakeChunk as unknown as DecodeScope["EncodedVideoChunk"],
    setInterval: (callback, every) => {
      const id = nextInterval++;
      intervals.set(id, { every, callback });
      return id;
    },
    clearInterval: (id) => void intervals.delete(id),
    // The fake pictures carry no timestamp, so they show at once and never wait on a timer.
    setTimeout: () => nextInterval++,
    clearTimeout: () => undefined,
    now: () => now,
  });

  const message = (bytes: number[]) => {
    const buffer = new ArrayBuffer(28 + bytes.length);
    new Uint8Array(buffer, 28).set(bytes);
    return buffer;
  };

  return {
    runtime,
    posted,
    intervals,
    decoder: () => FakeDecoder.instances.at(-1) as FakeDecoder,
    advance(ms: number) {
      now += ms;
    },
    /** Runs every queue report that would be due after `ms`. */
    tick() {
      for (const { callback } of intervals.values()) callback();
    },
    async configure(stream: DecodeConfigure = H264) {
      runtime.handle({ type: "configure", ...stream });
      await settle();
    },
    frame(sequence: number, keyframe: boolean, bytes: number[] = [sequence & 0xff]) {
      runtime.handle({
        type: "frame",
        id: sequence,
        keyframe,
        sequence,
        timestampUs: sequence * 33_333,
        message: message(bytes),
        payloadOffset: 28,
      });
    },
    keyframeRequests: () => posted.filter((response) => response.type === "keyframe-needed").length,
    failures: () =>
      posted.flatMap((response) => (response.type === "failed" ? [response.reason] : [])),
  };
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("configuring", () => {
  it("opens a decoder tuned for latency at the stream's level, and asks a keyframe", async () => {
    const h = harness();
    await h.configure();
    expect(FakeDecoder.asked).toEqual([{ codec: "avc1.640028", optimizeForLatency: true }]);
    expect(h.decoder().configs).toEqual([{ codec: "avc1.640028", optimizeForLatency: true }]);
    expect(h.keyframeRequests()).toBe(1);
  });

  it("decodes VP8 as it is", async () => {
    const h = harness();
    await h.configure({ ...H264, codec: "vp8" });
    expect(h.decoder().configs).toEqual([{ codec: "vp8", optimizeForLatency: true }]);
  });

  it("does nothing when the same stream is announced again", async () => {
    const h = harness();
    await h.configure();
    await h.configure();
    expect(FakeDecoder.instances).toHaveLength(1);
    expect(FakeDecoder.asked).toHaveLength(1);
  });

  it("opens a new decoder for another codec, size or share", async () => {
    const h = harness();
    await h.configure();
    const first = h.decoder();
    await h.configure({ ...H264, width: 2_560, height: 1_440, fps: 60 });
    expect(first.state).toBe("closed");
    expect(h.decoder().configs[0]?.codec).toBe("avc1.640033");
    const second = h.decoder();
    await h.configure({ ...H264, width: 2_560, height: 1_440, fps: 60, generation: "78" });
    expect(second.state).toBe("closed");
    await h.configure({ ...H264, codec: "vp8" });
    expect(FakeDecoder.instances).toHaveLength(4);
  });

  it("starts a new share's frames from sequence zero again", async () => {
    const h = harness();
    await h.configure();
    h.frame(500, true);
    h.frame(501, false);
    await h.configure({ ...H264, generation: "78" });
    h.frame(0, true);
    h.frame(1, false);
    expect(h.decoder().decoded).toHaveLength(2);
  });

  it("ignores the answer for a stream that was replaced meanwhile", async () => {
    const h = harness();
    let answer: (value: { supported: boolean }) => void = () => undefined;
    FakeDecoder.supported = new Promise((resolve) => (answer = resolve));
    h.runtime.handle({ type: "configure", ...H264 });
    FakeDecoder.supported = Promise.resolve({ supported: true });
    h.runtime.handle({ type: "configure", ...H264, generation: "78" });
    await settle();
    expect(FakeDecoder.instances).toHaveLength(1);
    answer({ supported: true });
    await settle();
    expect(FakeDecoder.instances).toHaveLength(1);
  });
});

describe("a stream that cannot be played", () => {
  it("fails as unsupported when the device does not decode the codec", async () => {
    const h = harness();
    FakeDecoder.supported = Promise.resolve({ supported: false });
    await h.configure();
    expect(h.failures()).toEqual(["unsupported"]);
    expect(FakeDecoder.instances).toHaveLength(0);
    h.frame(1, true);
    expect(FakeDecoder.instances).toHaveLength(0);
  });

  it("fails as unsupported when the support check itself fails", async () => {
    const h = harness();
    FakeDecoder.supported = Promise.reject(new TypeError("bad config"));
    await h.configure();
    expect(h.failures()).toEqual(["unsupported"]);
  });

  it("fails as unsupported for a size no H.264 level carries, unasked", async () => {
    const h = harness();
    await h.configure({ ...H264, width: 9_000, height: 9_000 });
    expect(h.failures()).toEqual(["unsupported"]);
    expect(FakeDecoder.asked).toHaveLength(0);
  });

  it("fails as unsupported when the decoder will not open", async () => {
    const h = harness();
    FakeDecoder.construct = () => {
      throw new TypeError("no decoder");
    };
    await h.configure();
    expect(h.failures()).toEqual(["unsupported"]);
  });

  it("tries again when the stream is announced anew", async () => {
    const h = harness();
    FakeDecoder.supported = Promise.resolve({ supported: false });
    await h.configure();
    FakeDecoder.supported = Promise.resolve({ supported: true });
    await h.configure({ ...H264, codec: "vp8" });
    expect(h.decoder().state).toBe("configured");
    expect(h.failures()).toEqual(["unsupported"]);
  });
});

describe("decoding", () => {
  it("waits for a keyframe, then decodes in order", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, false);
    expect(h.decoder().decoded).toHaveLength(0);
    h.frame(2, true, [9, 8, 7]);
    h.frame(3, false, [6]);
    expect(h.decoder().decoded).toEqual([
      { type: "key", timestamp: 2 * 33_333, bytes: [9, 8, 7] },
      { type: "delta", timestamp: 3 * 33_333, bytes: [6] },
    ]);
  });

  it("asks for a keyframe when frames come before the decoder is ready", async () => {
    const h = harness();
    h.frame(1, true);
    expect(h.keyframeRequests()).toBe(1);
    h.runtime.handle({ type: "configure", ...H264 });
    h.frame(2, true);
    expect(FakeDecoder.instances).toHaveLength(0);
  });

  it("skips to the next keyframe after a gap, and asks for it", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.advance(KEYFRAME_REQUEST_INTERVAL_MS);
    h.frame(2, false);
    h.frame(4, false);
    h.frame(5, false);
    expect(h.decoder().decoded.map((chunk) => chunk.timestamp)).toEqual([33_333, 66_666]);
    expect(h.keyframeRequests()).toBe(2);
    // A keyframe, wherever the sequence stands, resumes.
    h.frame(9, true);
    h.frame(10, false);
    expect(h.decoder().decoded).toHaveLength(4);
  });

  it("drops a frame it already decoded, or one that came late", async () => {
    const h = harness();
    await h.configure();
    h.frame(5, true);
    h.frame(6, false);
    h.frame(6, false);
    h.frame(4, false);
    h.frame(7, false);
    expect(h.decoder().decoded).toHaveLength(3);
  });

  it("asks for a keyframe once a second at most", async () => {
    const h = harness();
    await h.configure();
    const before = h.keyframeRequests();
    for (let sequence = 1; sequence <= 20; sequence += 1) h.frame(sequence, false);
    expect(h.keyframeRequests()).toBe(before);
    h.advance(KEYFRAME_REQUEST_INTERVAL_MS - 1);
    h.frame(21, false);
    expect(h.keyframeRequests()).toBe(before);
    h.advance(1);
    h.frame(22, false);
    expect(h.keyframeRequests()).toBe(before + 1);
  });

  it("skips to the next keyframe when the decoder is full", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.frame(2, false);
    h.decoder().decodeQueueSize = MAX_DECODE_QUEUE + 1;
    h.advance(KEYFRAME_REQUEST_INTERVAL_MS);
    h.frame(3, false);
    h.decoder().decodeQueueSize = 0;
    h.frame(4, false);
    expect(h.decoder().decoded).toHaveLength(2);
    expect(h.keyframeRequests()).toBe(2);
    h.frame(5, true);
    expect(h.decoder().decoded).toHaveLength(3);
  });

  it("starts the decoder over at a keyframe that finds it full", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.decoder().decodeQueueSize = MAX_DECODE_QUEUE + 1;
    h.frame(2, true);
    expect(h.decoder().resets).toBe(1);
    expect(h.decoder().configs).toHaveLength(2);
    expect(h.decoder().decoded).toHaveLength(2);
    expect(h.decoder().decoded[1]?.type).toBe("key");
  });

  it("takes a decode call that throws for a decoder failure", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    const broken = h.decoder();
    broken.throwOnDecode = true;
    h.frame(2, false);
    expect(FakeDecoder.instances).toHaveLength(2);
    expect(broken.state).toBe("closed");
    h.frame(3, false);
    expect(h.decoder().decoded).toHaveLength(0);
  });
});

describe("drawing", () => {
  it("draws a decoded frame to the canvas, sized to the frame, and closes it", async () => {
    const h = harness();
    const canvas = new FakeCanvas();
    h.runtime.handle({ type: "attach", canvas: canvas as unknown as OffscreenCanvas });
    await h.configure();
    const frame = new FakeFrame(1_920, 1_080);
    h.decoder().output(frame);
    expect(canvas.width).toBe(1_920);
    expect(canvas.height).toBe(1_080);
    expect(canvas.drawn).toEqual([frame]);
    expect(frame.closed).toBe(true);
    expect(canvas.options).toEqual({ alpha: false, desynchronized: true });
  });

  it("tells the size of the picture once, and again when it changes", async () => {
    const h = harness();
    h.runtime.handle({ type: "attach", canvas: new FakeCanvas() as unknown as OffscreenCanvas });
    await h.configure();
    h.decoder().output(new FakeFrame(1_920, 1_080));
    h.decoder().output(new FakeFrame(1_920, 1_080));
    h.decoder().output(new FakeFrame(1_280, 720));
    expect(h.posted.filter((response) => response.type === "size")).toEqual([
      { type: "size", width: 1_920, height: 1_080 },
      { type: "size", width: 1_280, height: 720 },
    ]);
  });

  it("closes a frame it has no canvas for", async () => {
    const h = harness();
    await h.configure();
    const frame = new FakeFrame(1_920, 1_080);
    h.decoder().output(frame);
    expect(frame.closed).toBe(true);
    expect(h.posted.some((response) => response.type === "size")).toBe(false);
  });

  it("keeps the picture when the stage brings a new canvas", async () => {
    const h = harness();
    const first = new FakeCanvas();
    h.runtime.handle({ type: "attach", canvas: first as unknown as OffscreenCanvas });
    await h.configure();
    h.decoder().output(new FakeFrame(1_920, 1_080));

    const second = new FakeCanvas();
    h.runtime.handle({ type: "attach", canvas: second as unknown as OffscreenCanvas });
    expect(second.width).toBe(1_920);
    expect(second.height).toBe(1_080);
    expect(second.drawn).toEqual([first]);

    const frame = new FakeFrame(1_920, 1_080);
    h.decoder().output(frame);
    expect(second.drawn).toHaveLength(2);
    expect(first.drawn).toHaveLength(1);
  });
});

describe("a decoder that fails", () => {
  it("is made anew, and waits for a keyframe", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    const broken = h.decoder();
    broken.fail();
    expect(broken.state).toBe("closed");
    expect(FakeDecoder.instances).toHaveLength(2);
    h.frame(2, false);
    expect(h.decoder().decoded).toHaveLength(0);
    h.frame(3, true);
    expect(h.decoder().decoded).toHaveLength(1);
    expect(h.failures()).toEqual([]);
  });

  it("ends the stream as not playable after three failures within ten seconds", async () => {
    const h = harness();
    await h.configure();
    h.decoder().fail();
    h.advance(1_000);
    h.decoder().fail();
    h.advance(1_000);
    h.decoder().fail();
    expect(h.failures()).toEqual(["decode_error"]);
    const decoders = FakeDecoder.instances.length;
    h.frame(1, true);
    expect(FakeDecoder.instances).toHaveLength(decoders);
  });

  it("forgets failures that are older than ten seconds", async () => {
    const h = harness();
    await h.configure();
    for (let round = 0; round < 5; round += 1) {
      h.decoder().fail();
      h.advance(FAILURE_WINDOW_MS);
    }
    expect(h.failures()).toEqual([]);
  });
});

describe("the queue reports", () => {
  it("tell how many frames wait, twice a second, while a decoder runs", async () => {
    const h = harness();
    await h.configure();
    expect([...h.intervals.values()].map((timer) => timer.every)).toEqual([
      QUEUE_REPORT_INTERVAL_MS,
    ]);
    h.decoder().decodeQueueSize = 2;
    h.tick();
    h.decoder().decodeQueueSize = 0;
    h.tick();
    expect(h.posted.filter((response) => response.type === "queue")).toEqual([
      { type: "queue", frames: 2 },
      { type: "queue", frames: 0 },
    ]);
  });

  it("stop with the decoder", async () => {
    const h = harness();
    await h.configure();
    h.runtime.handle({ type: "close" });
    expect(h.intervals.size).toBe(0);
    await h.configure({ ...H264, codec: "vp8" });
    expect(h.intervals.size).toBe(1);
    await h.configure({ ...H264, codec: "h264_annexb", width: 1_280, height: 720 });
    expect(h.intervals.size).toBe(1);
  });
});

describe("closing", () => {
  it("closes the decoder, forgets the stream and decodes nothing more", async () => {
    const h = harness();
    const canvas = new FakeCanvas();
    h.runtime.handle({ type: "attach", canvas: canvas as unknown as OffscreenCanvas });
    await h.configure();
    const decoder = h.decoder();
    h.runtime.handle({ type: "close" });
    expect(decoder.state).toBe("closed");
    h.frame(1, true);
    expect(decoder.decoded).toHaveLength(0);

    const late = new FakeFrame(1_920, 1_080);
    decoder.output(late);
    expect(late.closed).toBe(true);
    expect(canvas.drawn).toHaveLength(0);
  });

  it("ignores the answer of a support check that was under way", async () => {
    const h = harness();
    let answer: (value: { supported: boolean }) => void = () => undefined;
    FakeDecoder.supported = new Promise((resolve) => (answer = resolve));
    h.runtime.handle({ type: "configure", ...H264 });
    h.runtime.handle({ type: "close" });
    answer({ supported: true });
    await settle();
    expect(FakeDecoder.instances).toHaveLength(0);
  });
});

it("acknowledges consumed buffers even when the codec rejects or skips their frames", async () => {
  const h = harness();
  h.frame(0, false);
  await h.configure();
  h.frame(1, true);
  h.decoder().throwOnDecode = true;
  h.frame(2, false);
  expect(h.posted.filter(r => r.type === "consumed")).toEqual([
    { type: "consumed", id: 0 }, { type: "consumed", id: 1 }, { type: "consumed", id: 2 },
  ]);
});
