import { describe, expect, it, vi } from "vitest";

import type { StreamInfo, ViewerFrame } from "../../bridge/screenShareBridge";

import type { DecodeRequest, DecodeResponse } from "./decodeRuntime";
import {
  createStreamDecoder,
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
