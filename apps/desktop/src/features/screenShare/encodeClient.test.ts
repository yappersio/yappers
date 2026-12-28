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

const settings = {
  encodings: [{
    id: 0,
    choice,
    size: { width: 1_280, height: 720 },
    fps: 30,
    bitrateBps: 1_500_000,
  }],
  generation: 7n,
  track: "screen" as const,
};

describe("the encode client", () => {
  it("moves a port rather than the unsupported capture stream with the start", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onBatch: vi.fn(), onError: vi.fn() }, () => worker, false);
    const stream = readable();
    client.start({ ...settings, readable: stream });
    expect(posted).toHaveLength(1);
    expect(posted[0]?.request).toMatchObject({
      type: "start",
      ...settings,
    });
    expect(posted[0]?.request).not.toHaveProperty("readable");
    expect(posted[0]?.transfer?.[0]).toBeInstanceOf(MessagePort);
    client.stop();
  });

  it("moves the capture stream itself where the webview transfers streams", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onBatch: vi.fn(), onError: vi.fn() }, () => worker, true);
    const stream = readable();
    client.start({ ...settings, readable: stream });
    const replacement = readable();
    client.replaceSource({ readable: replacement });
    expect(posted.map(({ request }) => request)).toMatchObject([
      { type: "start", readable: stream },
      { type: "source", readable: replacement },
    ]);
    expect(posted.map(({ transfer }) => transfer?.[0])).toEqual([stream, replacement]);
    client.stop();
  });

  it("moves a camera track to a worker that can read it", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onBatch: vi.fn(), onError: vi.fn() }, () => worker, false);
    const track = { kind: "video" } as unknown as MediaStreamTrack;
    client.start({ ...settings, track: "camera", cameraTrack: track });
    expect(posted[0]?.request).toMatchObject({ type: "start", track: "camera", cameraTrack: track });
    expect(posted[0]?.request).not.toHaveProperty("port");
    expect(posted[0]?.transfer?.[0]).toBe(track);
    client.stop();
  });

  it("passes a new source, the targets and a named keyframe request on", () => {
    const { worker, posted } = fakeWorker();
    const client = createEncodeClient({ onBatch: vi.fn(), onError: vi.fn() }, () => worker, false);
    const stream = readable();
    client.replaceSource({ readable: stream });
    client.setTargets({
      encoding: 1,
      bitrateBps: 120_000,
      fps: 15,
      size: { width: 320, height: 180 },
      choice,
      scale: true,
    });
    client.requestKeyframe(1);
    expect(posted.map(({ request }) => request)).toEqual([
      { type: "source", port: expect.any(MessagePort) },
      {
        type: "targets",
        encoding: 1,
        bitrateBps: 120_000,
        fps: 15,
        size: { width: 320, height: 180 },
        choice,
        scale: true,
      },
      { type: "keyframe", encoding: 1 },
    ]);
    expect(posted[0]?.transfer?.[0]).toBeInstanceOf(MessagePort);
    expect(posted[1]?.transfer).toBeUndefined();
    client.stop();
  });

  it("hands on a camera encoding's new shape", () => {
    const { worker, reply } = fakeWorker();
    const handlers = { onBatch: vi.fn(), onError: vi.fn(), onResize: vi.fn() };
    createEncodeClient(handlers, () => worker, false);
    reply({ type: "resize", encoding: 0, size: { width: 360, height: 640 } });
    expect(handlers.onResize).toHaveBeenCalledExactlyOnceWith(0, { width: 360, height: 640 });
    expect(handlers.onBatch).not.toHaveBeenCalled();
  });

  it("hands on the batches the worker posts, and its failures", () => {
    const { worker, reply } = fakeWorker();
    const handlers = { onBatch: vi.fn(), onError: vi.fn() };
    createEncodeClient(handlers, () => worker, false);
    const batch = new ArrayBuffer(30);
    const frames = [{ encoding: 0, keyframe: true, sequence: 4, bytes: 12 }];
    const stats = [{
      encoding: 0,
      captured: 4,
      encoded: 4,
      droppedQueue: 0,
      repeated: 0,
      encodeMsTotal: 8,
      keyframes: 1,
      bytes: 48,
    }];
    reply({ type: "chunks", batch, frames, stats });
    expect(handlers.onBatch).toHaveBeenCalledExactlyOnceWith({ batch, frames, stats });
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

  it("probes the worker once for its own track processor", async () => {
    const { worker, posted, reply } = fakeWorker();
    const client = createEncodeClient({ onBatch: vi.fn(), onError: vi.fn() }, () => worker, false);
    const first = client.workerCapabilities();
    const second = client.workerCapabilities();
    expect(posted.map(({ request }) => request)).toEqual([{ type: "probe" }]);
    reply({ type: "probe", trackProcessor: true });
    await expect(first).resolves.toEqual({ trackProcessor: true });
    await expect(second).resolves.toEqual({ trackProcessor: true });
    await expect(client.workerCapabilities()).resolves.toEqual({ trackProcessor: true });
    client.stop();
  });

  it("stops the worker once, and hears nothing afterwards", () => {
    const { worker, posted, reply } = fakeWorker();
    const handlers = { onBatch: vi.fn(), onError: vi.fn() };
    const client = createEncodeClient(handlers, () => worker, false);
    client.stop();
    client.stop();
    expect(posted.map(({ request }) => request)).toEqual([{ type: "stop" }]);
    expect(worker.terminate).toHaveBeenCalledOnce();

    reply({
      type: "chunks",
      batch: new ArrayBuffer(1),
      frames: [{ encoding: 0, keyframe: false, sequence: 1, bytes: 1 }],
      stats: [],
    });
    reply({ type: "error", message: "late" });
    worker.onerror?.({ message: "late" } as ErrorEvent);
    expect(handlers.onBatch).not.toHaveBeenCalled();
    expect(handlers.onError).not.toHaveBeenCalled();
  });
});
