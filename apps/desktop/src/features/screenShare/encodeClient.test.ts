import { describe, expect, it, vi } from "vitest";

import { createEncodeClient, type EncodeWorkerLike, type EncodeWorkerRequest } from "./encodeClient";
import type { EncodeResponse } from "./encodeRuntime";
import type { EncoderChoice } from "./screenSharePresets";

function fakeWorker() {
  const posted: Array<{ request: EncodeWorkerRequest; transfer: Transferable[] | undefined }> = [];
  const worker: EncodeWorkerLike = {
    postMessage: (request, transfer) => void posted.push({ request, transfer }),
    terminate: vi.fn(),
    onmessage: null,
    onerror: null,
  };
  const reply = (response: EncodeResponse) =>
    worker.onmessage?.({ data: response } as MessageEvent<EncodeResponse>);
  return { worker, posted, reply };
}

const readable = () => new ReadableStream<VideoFrame>();

const choice: EncoderChoice = {
  codec: "vp8",
  codecString: "vp8",
  hardwareAcceleration: "no-preference",
};

describe("the encode client", () => {
  it("moves a port rather than the unsupported capture stream with the start", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onFrame: vi.fn(), onError: vi.fn() }, () => worker, false);
    const stream = readable();
    client.start({
      readable: stream,
      choice,
      size: { width: 1_280, height: 720 },
      fps: 30,
      bitrateBps: 1_500_000,
      generation: 7n,
      track: "screen",
      encoding: 0,
    });
    expect(posted).toHaveLength(1);
    expect(posted[0]?.request).toMatchObject({
      type: "start",
      size: { width: 1_280, height: 720 },
      fps: 30,
      bitrateBps: 1_500_000,
      generation: 7n,
      track: "screen",
      encoding: 0,
    });
    expect(posted[0]?.request).not.toHaveProperty("readable");
    expect(posted[0]?.transfer?.[0]).toBeInstanceOf(MessagePort);
    client.stop();
  });

  it("moves the capture stream itself where the webview transfers streams", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onFrame: vi.fn(), onError: vi.fn() }, () => worker, true);
    const stream = readable();
    client.start({
      readable: stream,
      choice,
      size: { width: 1_280, height: 720 },
      fps: 30,
      bitrateBps: 1_500_000,
      generation: 7n,
      track: "screen",
      encoding: 0,
    });
    const replacement = readable();
    client.replaceSource(replacement);
    expect(posted.map(({ request }) => request)).toMatchObject([
      { type: "start", readable: stream },
      { type: "source", readable: replacement },
    ]);
    expect(posted.map(({ transfer }) => transfer?.[0])).toEqual([stream, replacement]);
    client.stop();
  });

  it("passes a new source, the targets and a keyframe request on", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onFrame: vi.fn(), onError: vi.fn() }, () => worker, false);
    const stream = readable();
    client.replaceSource(stream);
    client.setTargets({ bitrateBps: 900_000, fps: 15, size: { width: 640, height: 360 }, choice });
    client.requestKeyframe();
    expect(posted.map(({ request }) => request)).toEqual([
      { type: "source", port: expect.any(MessagePort) },
      { type: "targets", bitrateBps: 900_000, fps: 15, size: { width: 640, height: 360 }, choice },
      { type: "keyframe" },
    ]);
    expect(posted[0]?.transfer?.[0]).toBeInstanceOf(MessagePort);
    expect(posted[1]?.transfer).toBeUndefined();
    client.stop();
  });

  it("hands on the frames the worker posts, and its failures", () => {
    const { worker, reply } = fakeWorker();
    const handlers = { onFrame: vi.fn(), onError: vi.fn() };
    createEncodeClient(handlers, () => worker, false);
    const message = new ArrayBuffer(30);
    reply({ type: "chunk", message, keyframe: true, sequence: 4, encoding: 0 });
    expect(handlers.onFrame).toHaveBeenCalledExactlyOnceWith({
      message,
      keyframe: true,
      sequence: 4,
      encoding: 0,
    });
    reply({ type: "error", message: "encoder lost" });
    expect(handlers.onError).toHaveBeenCalledExactlyOnceWith("encoder lost");
    worker.onerror?.({ message: "script error" } as ErrorEvent);
    worker.onerror?.({ message: "" } as ErrorEvent);
    expect(handlers.onError.mock.calls.map(([message]) => message)).toEqual([
      "encoder lost",
      "script error",
      "the encode worker failed",
    ]);
  });

  it("stops the worker once, and hears nothing afterwards", () => {
    const { worker, posted, reply } = fakeWorker();
    const handlers = { onFrame: vi.fn(), onError: vi.fn() };
    const client = createEncodeClient(handlers, () => worker, false);
    client.stop();
    client.stop();
    expect(posted.map(({ request }) => request)).toEqual([{ type: "stop" }]);
    expect(worker.terminate).toHaveBeenCalledOnce();

    reply({ type: "chunk", message: new ArrayBuffer(1), keyframe: false, sequence: 1, encoding: 0 });
    reply({ type: "error", message: "late" });
    worker.onerror?.({ message: "late" } as ErrorEvent);
    expect(handlers.onFrame).not.toHaveBeenCalled();
    expect(handlers.onError).not.toHaveBeenCalled();
  });
});
