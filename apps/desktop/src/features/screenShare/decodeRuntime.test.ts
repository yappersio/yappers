import { describe, expect, it } from "vitest";

import {
  createDecodeRuntime,
  DECODE_LAG_MS,
  FAILURE_WINDOW_MS,
  KEYFRAME_REQUEST_INTERVAL_MS,
  MAX_DECODE_BURST,
  MAX_DECODE_QUEUE,
  QUEUE_REPORT_INTERVAL_MS,
  type DecodeConfigure,
  type DecodeResponse,
  type DecodeScope,
} from "./decodeRuntime";
import { PLAYOUT_MAX_MS } from "./playoutDelay";

// A worker scope with fakes for what WebCodecs would do and a manual clock: the test feeds frames
// and reads what the runtime decodes, draws and posts. One runtime hosts several decoders; every
// request and answer names its decoder.

class FakeFrame {
  closed = false;
  constructor(readonly displayWidth: number, readonly displayHeight: number,
    readonly timestamp?: number) {}
  close() { this.closed = true; }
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
  configure(config: VideoDecoderConfig) { this.configs.push(config); this.state = "configured"; }
  decode(chunk: { init: { type: string; timestamp: number; data: Uint8Array } }) {
    if (this.throwOnDecode) throw new DOMException("closed codec", "InvalidStateError");
    this.decoded.push({ type: chunk.init.type, timestamp: chunk.init.timestamp,
      bytes: [...chunk.init.data] });
  }
  reset() { this.resets += 1; this.state = "unconfigured"; }
  close() { this.state = "closed"; }
  output(frame: FakeFrame) { this.init.output(frame as unknown as VideoFrame); }
  fail() { this.init.error(new DOMException("decoder failed", "EncodingError")); }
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
    decoder: (index = -1) => FakeDecoder.instances.at(index) as FakeDecoder,
    advance(ms: number) { now += ms; },
    tick() { for (const { callback } of intervals.values()) callback(); },
    async configure(stream: DecodeConfigure = H264, decoder = 1) {
      runtime.handle({ type: "configure", decoder, ...stream });
      await settle();
    },
    frame(sequence: number, keyframe: boolean, bytes: number[] = [sequence & 0xff], decoder = 1) {
      runtime.handle({
        type: "frame", decoder, id: sequence, keyframe, sequence,
        timestampUs: sequence * 33_333, message: message(bytes), payloadOffset: 28,
      });
    },
    attach(canvas: FakeCanvas, decoder = 1) {
      runtime.handle({ type: "attach", decoder, canvas: canvas as unknown as OffscreenCanvas });
    },
    keyframeRequests(decoder?: number) {
      return posted.filter((response) => response.type === "keyframe-needed" &&
        (decoder === undefined || response.decoder === decoder)).length;
    },
    failures() {
      return posted.flatMap((response) => response.type === "failed" ? [response.reason] : []);
    },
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
    expect(h.keyframeRequests(1)).toBe(1);
  });

  it("asks software for a low camera picture", async () => {
    const h = harness();
    await h.configure({ ...H264, codec: "vp8", width: 320, height: 180, fps: 15, software: true });
    expect(h.decoder().configs[0]).toMatchObject({
      codec: "vp8", hardwareAcceleration: "prefer-software",
    });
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
  });

  it("hosts several decoders, each with its own stream", async () => {
    const h = harness();
    await h.configure(H264, 1);
    await h.configure({ ...H264, codec: "vp8", width: 320, height: 180, fps: 15 }, 2);
    expect(FakeDecoder.instances).toHaveLength(2);
    h.frame(1, true, [1], 1);
    h.frame(1, true, [2], 2);
    expect(h.decoder(0).decoded).toHaveLength(1);
    expect(h.decoder(1).decoded).toHaveLength(1);
    // One decoder's failure leaves the other's decoder alone.
    h.decoder(0).fail();
    await settle();
    expect(FakeDecoder.instances).toHaveLength(3);
    expect(h.decoder(2)).not.toBe(h.decoder(1));
    h.frame(2, false, [3], 2);
    expect(h.decoder(1).decoded).toHaveLength(2);
  });

  it("decodes the keyframe that came behind a new size, before its decoder was ready", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    const asked = h.keyframeRequests();
    // The sharer lowered its size: the info, and at once the first frames at that size.
    h.runtime.handle({ type: "configure", decoder: 1, ...H264, width: 1_280, height: 720 });
    h.frame(2, true, [2]);
    h.frame(3, false, [3]);
    h.frame(4, false, [4]);
    await settle();
    expect(FakeDecoder.instances).toHaveLength(2);
    expect(h.decoder().decoded.map((chunk) => chunk.bytes)).toEqual([[2], [3], [4]]);
    expect(h.keyframeRequests()).toBe(asked);
    h.frame(5, false);
    expect(h.decoder().decoded).toHaveLength(4);
  });

  it("asks for a keyframe when only delta frames came before its decoder was ready", async () => {
    const h = harness();
    h.runtime.handle({ type: "configure", decoder: 1, ...H264 });
    h.frame(7, false);
    await settle();
    expect(h.decoder().decoded).toHaveLength(0);
    expect(h.keyframeRequests()).toBe(1);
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
});

describe("a stream that cannot be played", () => {
  it("fails as unsupported when the device does not decode the codec", async () => {
    const h = harness();
    FakeDecoder.supported = Promise.resolve({ supported: false });
    await h.configure();
    expect(h.failures()).toEqual(["unsupported"]);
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

  it("skips to the next keyframe when the decoder stays full", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.advance(KEYFRAME_REQUEST_INTERVAL_MS);
    h.decoder().decodeQueueSize = MAX_DECODE_QUEUE + 1;
    h.frame(2, false);
    h.advance(DECODE_LAG_MS);
    h.frame(3, false);
    h.decoder().decodeQueueSize = 0;
    h.frame(4, false);
    expect(h.decoder().decoded).toHaveLength(2);
    expect(h.keyframeRequests()).toBe(2);
    h.frame(5, true);
    expect(h.decoder().decoded).toHaveLength(3);
  });

  it("decodes the burst a late frame let go, without a keyframe", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    const asked = h.keyframeRequests();
    h.advance(KEYFRAME_REQUEST_INTERVAL_MS);
    // Two thirds of a second at 30 fps, at once: the decoder takes them slower than they come.
    for (let sequence = 2; sequence <= 21; sequence += 1) {
      h.decoder().decodeQueueSize = sequence - 1;
      h.frame(sequence, false);
    }
    expect(h.decoder().decoded).toHaveLength(21);
    // It drains, and the next second starts from a decoder that keeps up.
    h.advance(DECODE_LAG_MS);
    h.decoder().decodeQueueSize = 1;
    h.frame(22, false);
    h.decoder().decodeQueueSize = MAX_DECODE_QUEUE + 1;
    h.frame(23, false);
    expect(h.decoder().decoded).toHaveLength(23);
    expect(h.keyframeRequests()).toBe(asked);
  });

  it("never lets more than the burst wait in the decoder", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    // The decoder drains nothing: each frame it takes waits in it.
    for (let sequence = 2; sequence <= MAX_DECODE_BURST + 10; sequence += 1) {
      h.decoder().decodeQueueSize = h.decoder().decoded.length;
      h.frame(sequence, false);
    }
    expect(h.decoder().decoded).toHaveLength(MAX_DECODE_BURST);
  });

  it("starts the decoder over at a keyframe that finds it full", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.decoder().decodeQueueSize = MAX_DECODE_QUEUE + 1;
    h.frame(2, true);
    expect(h.decoder().resets).toBe(1);
    expect(h.decoder().configs).toHaveLength(2);
    expect(h.decoder().decoded[1]?.type).toBe("key");
  });
});

describe("drawing", () => {
  it("draws a decoded frame to its decoder's canvas and closes it", async () => {
    const h = harness();
    const canvas = new FakeCanvas();
    h.attach(canvas);
    await h.configure();
    const frame = new FakeFrame(1_920, 1_080);
    h.decoder().output(frame);
    expect(canvas.width).toBe(1_920);
    expect(canvas.height).toBe(1_080);
    expect(canvas.drawn).toEqual([frame]);
    expect(frame.closed).toBe(true);
    expect(canvas.options).toEqual({ alpha: false, desynchronized: true });
  });

  it("tells the size once per decoder, and again when it changes", async () => {
    const h = harness();
    h.attach(new FakeCanvas(), 1);
    h.attach(new FakeCanvas(), 2);
    await h.configure(H264, 1);
    await h.configure({ ...H264, codec: "vp8", width: 320, height: 180, fps: 15 }, 2);
    h.decoder(0).output(new FakeFrame(1_920, 1_080));
    h.decoder(0).output(new FakeFrame(1_920, 1_080));
    h.decoder(1).output(new FakeFrame(320, 180));
    expect(h.posted.filter((response) => response.type === "size")).toEqual([
      { type: "size", decoder: 1, width: 1_920, height: 1_080 },
      { type: "size", decoder: 2, width: 320, height: 180 },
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
    h.attach(first);
    await h.configure();
    h.decoder().output(new FakeFrame(1_920, 1_080));
    const second = new FakeCanvas();
    h.attach(second);
    expect(second.width).toBe(1_920);
    expect(second.drawn).toEqual([first]);
  });
});

describe("detaching a canvas", () => {
  it("hands it back, transferred, and forgets the decoder", async () => {
    const h = harness();
    const canvas = new FakeCanvas();
    h.attach(canvas);
    await h.configure();
    const transferred: Transferable[][] = [];
    const runtime = createDecodeRuntime({
      postMessage: (message, transfer) => { h.posted.push(message); transferred.push(transfer ?? []); },
      VideoDecoder: FakeDecoder as unknown as DecodeScope["VideoDecoder"],
      EncodedVideoChunk: FakeChunk as unknown as DecodeScope["EncodedVideoChunk"],
      setInterval: () => 1,
      clearInterval: () => undefined,
      setTimeout: () => 1,
      clearTimeout: () => undefined,
      now: () => 0,
    });
    runtime.handle({ type: "attach", decoder: 1, canvas: canvas as unknown as OffscreenCanvas });
    runtime.handle({ type: "detach", decoder: 1 });
    const detached = h.posted.at(-1);
    expect(detached).toEqual({ type: "detached", decoder: 1, canvas });
    expect(transferred.at(-1)).toEqual([canvas]);
    runtime.handle({ type: "frame", decoder: 1, id: 1, keyframe: true, sequence: 1,
      timestampUs: 0, message: new ArrayBuffer(1), payloadOffset: 0 });
    expect(h.posted.filter((response) => response.type === "consumed")).toHaveLength(1);
  });

  it("answers with null when it holds no canvas", () => {
    const h = harness();
    h.runtime.handle({ type: "detach", decoder: 9 });
    expect(h.posted).toEqual([{ type: "detached", decoder: 9, canvas: null }]);
  });

  it("answers with null when a drawn canvas cannot be transferred again", () => {
    const posted: DecodeResponse[] = [];
    const canvas = new FakeCanvas();
    const runtime = createDecodeRuntime({
      postMessage: (message, transfer) => {
        if (transfer !== undefined && transfer.length > 0) {
          throw new DOMException("rendering context", "InvalidStateError");
        }
        posted.push(message);
      },
      VideoDecoder: FakeDecoder as unknown as DecodeScope["VideoDecoder"],
      EncodedVideoChunk: FakeChunk as unknown as DecodeScope["EncodedVideoChunk"],
      setInterval: () => 1,
      clearInterval: () => undefined,
      setTimeout: () => 1,
      clearTimeout: () => undefined,
      now: () => 0,
    });
    runtime.handle({ type: "attach", decoder: 1, canvas: canvas as unknown as OffscreenCanvas });
    runtime.handle({ type: "detach", decoder: 1 });
    expect(posted.at(-1)).toEqual({ type: "detached", decoder: 1, canvas: null });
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

  it("ends its stream as not playable after three failures within ten seconds", async () => {
    const h = harness();
    await h.configure();
    h.decoder().fail();
    h.advance(1_000);
    h.decoder().fail();
    h.advance(1_000);
    h.decoder().fail();
    expect(h.failures()).toEqual(["decode_error"]);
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

describe("the trouble reports", () => {
  const told = (h: ReturnType<typeof harness>) =>
    h.posted.filter((response) => response.type === "trouble");

  it("tell frames turned back with the next queue report, and nothing when there are none", async () => {
    const h = harness();
    await h.configure();
    h.tick();
    expect(told(h)).toEqual([]);
    h.frame(1, false);
    h.frame(2, false);
    h.tick();
    h.tick();
    expect(told(h)).toEqual([{ type: "trouble", decoder: 1, errors: 0, dropped: 2 }]);
  });

  it("tell a decoder failure at once", async () => {
    const h = harness();
    await h.configure();
    h.frame(1, true);
    h.decoder().fail();
    expect(told(h)).toEqual([{ type: "trouble", decoder: 1, errors: 1, dropped: 0 }]);
  });
});

describe("the queue reports", () => {
  it("tell how many frames wait, how many were drawn and when, twice a second", async () => {
    const h = harness();
    await h.configure();
    expect([...h.intervals.values()].map((timer) => timer.every)).toEqual([QUEUE_REPORT_INTERVAL_MS]);
    h.decoder().decodeQueueSize = 2;
    h.tick();
    expect(h.posted.filter((response) => response.type === "queue")).toEqual([
      { type: "queue", decoder: 1, frames: 2, drawn: 0, drawnTimestampUs: null },
    ]);
  });

  it("name the frame drawn last, not only how many were drawn", async () => {
    const h = harness();
    h.attach(new FakeCanvas());
    await h.configure();
    h.frame(1, true);
    h.frame(2, false);
    // Past the moment a picture may be held to play evenly.
    h.advance(PLAYOUT_MAX_MS);
    h.decoder().output(new FakeFrame(1_920, 1_080, 33_333));
    h.tick();
    expect(h.posted.filter((response) => response.type === "queue")).toEqual([
      { type: "queue", decoder: 1, frames: 0, drawn: 1, drawnTimestampUs: 33_333 },
    ]);
  });

  it("stop with the decoder", async () => {
    const h = harness();
    await h.configure();
    h.runtime.handle({ type: "close" });
    expect(h.intervals.size).toBe(0);
    await h.configure({ ...H264, codec: "vp8" });
    expect(h.intervals.size).toBe(1);
  });
});

describe("closing", () => {
  it("closes one decoder and leaves the others", async () => {
    const h = harness();
    await h.configure(H264, 1);
    await h.configure({ ...H264, codec: "vp8" }, 2);
    h.runtime.handle({ type: "close-decoder", decoder: 1 });
    expect(h.decoder(0).state).toBe("closed");
    expect(h.decoder(1).state).toBe("configured");
  });

  it("ignores the answer of a support check that was under way", async () => {
    const h = harness();
    let answer: (value: { supported: boolean }) => void = () => undefined;
    FakeDecoder.supported = new Promise((resolve) => (answer = resolve));
    h.runtime.handle({ type: "configure", decoder: 1, ...H264 });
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
    { type: "consumed", decoder: 1, id: 0 },
    { type: "consumed", decoder: 1, id: 1 },
    { type: "consumed", decoder: 1, id: 2 },
  ]);
});
