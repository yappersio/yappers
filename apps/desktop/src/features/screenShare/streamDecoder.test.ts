import { describe, expect, it, vi } from "vitest";

import type { StreamInfo, ViewerFrame } from "../../bridge/screenShareBridge";

import type { DecodeRequest, DecodeResponse } from "./decodeRuntime";
import {
  createStreamDecoder,
  MAX_DECODE_MESSAGES,
  MAX_DECODE_BYTES,
  type DecodeWorkerLike,
  type StreamDecoderHooks,
} from "./streamDecoder";

function fakeWorker() {
  const posted: Array<{ request: DecodeRequest; transfer: Transferable[] | undefined }> = [];
  const worker: DecodeWorkerLike = {
    postMessage: (request, transfer) => void posted.push({ request, transfer }),
    terminate: vi.fn(),
    onmessage: null,
    onerror: null,
  };
  const reply = (response: DecodeResponse) =>
    worker.onmessage?.({ data: response } as MessageEvent<DecodeResponse>);
  return { worker, posted, reply };
}

function hooks(): StreamDecoderHooks {
  return {
    onKeyframeNeeded: vi.fn(),
    onQueue: vi.fn(),
    onSize: vi.fn(),
    onFailed: vi.fn(),
  };
}

const info: StreamInfo = {
  generation: "12345678901234567890",
  codec: "h264_annexb",
  width: 1_920,
  height: 1_080,
  fps: 30,
  audio: false, source: "screen",
};

function viewerFrame(): ViewerFrame {
  return {
    keyframe: true,
    codec: "h264_annexb",
    generation: 12_345_678_901_234_567_890n,
    sequence: 7,
    timestampUs: 231_000,
    message: new ArrayBuffer(40),
    payloadOffset: 28,
  };
}

describe("the stream decoder", () => {
  it("hands the canvas's control to the worker", () => {
    const { worker, posted } = fakeWorker();
    const decoder = createStreamDecoder(hooks(), () => worker);
    const offscreen = {} as OffscreenCanvas;
    const canvas = { transferControlToOffscreen: vi.fn(() => offscreen) };
    decoder.attachCanvas(canvas as unknown as HTMLCanvasElement);
    expect(canvas.transferControlToOffscreen).toHaveBeenCalledOnce();
    expect(posted[0]?.request).toEqual({ type: "attach", canvas: offscreen });
    expect(posted[0]?.transfer).toEqual([offscreen]);
  });

  it("passes the stream's info on as the decoder's configuration", () => {
    const { worker, posted } = fakeWorker();
    createStreamDecoder(hooks(), () => worker).configure(info);
    expect(posted[0]?.request).toEqual({
      type: "configure",
      generation: "12345678901234567890",
      codec: "h264_annexb",
      width: 1_920,
      height: 1_080,
      fps: 30,
    });
    expect(posted[0]?.transfer).toBeUndefined();
  });

  it("moves a frame's buffer to the worker", () => {
    const { worker, posted } = fakeWorker();
    const frame = viewerFrame();
    createStreamDecoder(hooks(), () => worker).decode(frame);
    expect(posted[0]?.request).toEqual({
      type: "frame",
      id: 1,
      keyframe: true,
      sequence: 7,
      timestampUs: 231_000,
      message: frame.message,
      payloadOffset: 28,
    });
    expect(posted[0]?.transfer).toEqual([frame.message]);
  });

  it("tells the page what the worker tells it", () => {
    const { worker, reply } = fakeWorker();
    const seen = hooks();
    createStreamDecoder(seen, () => worker);
    reply({ type: "queue", frames: 2 });
    reply({ type: "keyframe-needed" });
    reply({ type: "size", width: 1_280, height: 720 });
    reply({ type: "failed", reason: "unsupported" });
    expect(seen.onQueue).toHaveBeenCalledExactlyOnceWith(2);
    expect(seen.onKeyframeNeeded).toHaveBeenCalledOnce();
    expect(seen.onSize).toHaveBeenCalledExactlyOnceWith({ width: 1_280, height: 720 });
    expect(seen.onFailed).toHaveBeenCalledExactlyOnceWith("unsupported");
  });

  it("takes a worker that dies for a stream that cannot be played", () => {
    const { worker } = fakeWorker();
    const seen = hooks();
    createStreamDecoder(seen, () => worker);
    worker.onerror?.({ message: "worker crashed" } as ErrorEvent);
    expect(seen.onFailed).toHaveBeenCalledExactlyOnceWith("decode_error");
  });

  it("closes the worker once, and does and hears nothing afterwards", () => {
    const { worker, posted, reply } = fakeWorker();
    const seen = hooks();
    const decoder = createStreamDecoder(seen, () => worker);
    decoder.close();
    decoder.close();
    expect(posted.map(({ request }) => request)).toEqual([{ type: "close" }]);
    expect(worker.terminate).toHaveBeenCalledOnce();

    const canvas = { transferControlToOffscreen: vi.fn() };
    decoder.attachCanvas(canvas as unknown as HTMLCanvasElement);
    decoder.configure(info);
    decoder.decode(viewerFrame());
    expect(canvas.transferControlToOffscreen).not.toHaveBeenCalled();
    expect(posted).toHaveLength(1);

    reply({ type: "queue", frames: 3 });
    reply({ type: "failed", reason: "decode_error" });
    worker.onerror?.({ message: "late" } as ErrorEvent);
    expect(seen.onQueue).not.toHaveBeenCalled();
    expect(seen.onFailed).not.toHaveBeenCalled();
  });
});

function pausedWorker() {
  type Frame = Extract<DecodeRequest, { type: "frame" }>;
  const buffers = new Map<number, Frame>();
  const worker: DecodeWorkerLike = {
    onmessage: null, onerror: null,
    postMessage(request, transfer) {
      if (request.type === "frame") {
        const owned = structuredClone(request, { transfer: transfer ?? [] });
        buffers.set(owned.id, owned);
      }
    },
    terminate: vi.fn(() => buffers.clear()),
  };
  return { worker, buffers,
    bytes: () => [...buffers.values()].reduce((sum, f) => sum + f.message.byteLength, 0),
    consume() {
      const id = buffers.keys().next().value!;
      buffers.delete(id);
      worker.onmessage?.({ data: { type: "consumed", id } } as MessageEvent<DecodeResponse>);
    },
  };
}

it("bounds a non-consuming worker independently by message count and bytes while another watch flows", () => {
  for (const size of [64 * 1024, MAX_DECODE_BYTES / 2]) {
    const blocked = pausedWorker(), healthy = pausedWorker();
    const seen = { ...hooks(), onOverload: vi.fn() };
    const decoder = createStreamDecoder(seen, () => blocked.worker);
    const other = createStreamDecoder(hooks(), () => healthy.worker);
    for (let i = 0; i < 50; i++) {
      const frame = { ...viewerFrame(), sequence: i, message: new ArrayBuffer(size) };
      decoder.decode(frame);
      other.decode({ ...viewerFrame(), sequence: i });
      healthy.consume();
      expect(blocked.buffers.size).toBeLessThanOrEqual(MAX_DECODE_MESSAGES);
      expect(blocked.bytes()).toBeLessThanOrEqual(MAX_DECODE_BYTES);
      expect(healthy.bytes()).toBe(0);
    }
    expect(blocked.buffers.size).toBe(size < MAX_DECODE_BYTES / 2 ? 4 : 2);
    expect(seen.onOverload).toHaveBeenCalledOnce();
    decoder.close(); other.close();
    expect(blocked.bytes()).toBe(0);
    expect(blocked.worker.onmessage).toBeNull();
    expect(blocked.worker.onerror).toBeNull();
  }
});

it("resumes at a keyframe after worker-inbox overflow, with one coalesced request", () => {
  const stalled = pausedWorker(), seen = hooks();
  const decoder = createStreamDecoder(seen, () => stalled.worker);
  for (let i = 0; i <= MAX_DECODE_MESSAGES; i++) {
    decoder.decode({ ...viewerFrame(), sequence: i });
  }
  stalled.consume();
  expect(seen.onKeyframeNeeded).toHaveBeenCalledOnce();
  const room = stalled.buffers.size;
  decoder.decode({ ...viewerFrame(), sequence: 6, keyframe: false });
  expect(stalled.buffers.size).toBe(room);
  decoder.decode({ ...viewerFrame(), sequence: 7, keyframe: true });
  expect(stalled.buffers.size).toBe(room + 1);
  decoder.close();
});

it("releases transferred buffers and callbacks across repeated decoder lifetimes", () => {
  for (let i = 0; i < 50; i++) {
    const stalled = pausedWorker(), seen = hooks();
    const decoder = createStreamDecoder(seen, () => stalled.worker);
    const frame = viewerFrame();
    decoder.decode(frame);
    expect(frame.message.byteLength).toBe(0);
    expect(stalled.bytes()).toBeGreaterThan(0);
    decoder.close();
    expect(stalled.bytes()).toBe(0);
    expect(stalled.worker.terminate).toHaveBeenCalledOnce();
    expect(stalled.worker.onmessage).toBeNull();
    expect(stalled.worker.onerror).toBeNull();
  }
});
