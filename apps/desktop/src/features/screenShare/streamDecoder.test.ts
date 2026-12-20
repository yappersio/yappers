import { describe, expect, it, vi } from "vitest";

import type { StreamInfo, ViewerFrame } from "../../bridge/screenShareBridge";
import { FRAME_BATCH_MAX_BYTES, MAX_FRAME_BATCH_RECORDS } from "../../bridge/screenShareFrame";

import type { DecodeRequest, DecodeResponse } from "./decodeRuntime";
import {
  createDecodeHost,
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
    onCanvasReplaced: vi.fn(),
  };
}

const info: StreamInfo = {
  generation: "12345678901234567890",
  sound: false,
  encodings: [{ id: 0, codec: "h264_annexb", width: 1_920, height: 1_080, fps: 30,
    bitrateKbps: 2500, temporalLayers: 0 }],
};

function viewerFrame(): ViewerFrame {
  return {
    keyframe: true,
    codec: "h264_annexb",
    track: "screen",
    encoding: 0,
    temporal: 0,
    generation: 12_345_678_901_234_567_890n,
    sequence: 7,
    timestampUs: 231_000,
    captureUnixUs: 0,
    message: new ArrayBuffer(40),
    payloadOffset: 40,
  };
}

function fakeCanvas(): HTMLCanvasElement {
  const offscreen = {} as OffscreenCanvas;
  return { transferControlToOffscreen: vi.fn(() => offscreen) } as unknown as HTMLCanvasElement;
}

describe("the decode host", () => {
  it("hands a canvas's control to the worker, named by its decoder", () => {
    const { worker, posted } = fakeWorker();
    const host = createDecodeHost(() => worker);
    const canvas = fakeCanvas();
    host.create(hooks(), { encoding: 0, canvas });
    expect(canvas.transferControlToOffscreen).toHaveBeenCalledOnce();
    expect(posted[0]?.request).toMatchObject({ type: "attach", decoder: 1 });
    expect(posted[0]?.transfer).toEqual([(canvas.transferControlToOffscreen as ReturnType<typeof vi.fn>)
      .mock.results[0]?.value]);
    host.close();
  });

  it("passes the asked encoding's configuration and its software wish", () => {
    const { worker, posted } = fakeWorker();
    const twoEncoding: StreamInfo = {
      ...info,
      encodings: [
        info.encodings[0]!,
        { id: 1, codec: "vp8", width: 320, height: 180, fps: 15, bitrateKbps: 150,
          temporalLayers: 0 },
      ],
    };
    const host = createDecodeHost(() => worker);
    host.create(hooks(), { encoding: 1, software: true }).configure(twoEncoding);
    expect(posted[0]?.request).toEqual({
      type: "configure", decoder: 1, generation: "12345678901234567890", codec: "vp8",
      width: 320, height: 180, fps: 15, software: true,
    });
    host.close();
  });

  it("moves a frame's buffer to its own decoder", () => {
    const { worker, posted } = fakeWorker();
    const host = createDecodeHost(() => worker);
    const decoder = host.create(hooks(), { encoding: 0 });
    const frame = viewerFrame();
    decoder.decode(frame);
    expect(posted[0]?.request).toEqual({
      type: "frame", decoder: 1, id: 1, keyframe: true, sequence: 7, timestampUs: 231_000,
      message: frame.message, payloadOffset: 40,
    });
    expect(posted[0]?.transfer).toEqual([frame.message]);
    host.close();
  });

  it("tells each decoder's hooks what the worker says", () => {
    const { worker, reply } = fakeWorker();
    const first = hooks(), second = hooks();
    const host = createDecodeHost(() => worker);
    host.create(first, { encoding: 0 });
    host.create(second, { encoding: 1 });
    reply({ type: "queue", decoder: 1, frames: 2, drawn: 5, drawnTimestampUs: 123 });
    reply({ type: "keyframe-needed", decoder: 1 });
    reply({ type: "size", decoder: 2, width: 1_280, height: 720 });
    reply({ type: "failed", decoder: 2, reason: "unsupported" });
    expect(first.onQueue).toHaveBeenCalledExactlyOnceWith(2, 5, 123);
    expect(second.onQueue).not.toHaveBeenCalled();
    expect(first.onKeyframeNeeded).toHaveBeenCalledOnce();
    expect(second.onSize).toHaveBeenCalledExactlyOnceWith({ width: 1_280, height: 720 });
    expect(second.onFailed).toHaveBeenCalledExactlyOnceWith("unsupported");
    expect(first.onFailed).not.toHaveBeenCalled();
    host.close();
  });

  it("restarts a dead shared worker and reattaches every decoder to a fresh canvas", () => {
    const first = fakeWorker(), second = fakeWorker();
    const workers = [first.worker, second.worker];
    let built = 0;
    const host = createDecodeHost(() => workers[built++]!);
    const one = hooks(), two = hooks();
    const oneCanvas = { current: fakeCanvas() };
    const twoCanvas = { current: fakeCanvas() };
    const a = host.create(one, {
      encoding: 0,
      canvas: oneCanvas.current,
      freshCanvas: () => (oneCanvas.current = fakeCanvas()),
    });
    const b = host.create(two, {
      encoding: 1,
      canvas: twoCanvas.current,
      freshCanvas: () => (twoCanvas.current = fakeCanvas()),
    });
    a.configure(info);
    b.configure(info);
    first.worker.onerror?.({ message: "crash" } as ErrorEvent);
    expect(first.worker.terminate).toHaveBeenCalledOnce();
    expect(one.onCanvasReplaced).toHaveBeenCalledOnce();
    expect(two.onCanvasReplaced).toHaveBeenCalledOnce();
    expect(second.posted.filter(({ request }) => request.type === "attach")).toHaveLength(2);
    expect(second.posted.filter(({ request }) => request.type === "configure")).toHaveLength(2);
    host.close();
  });

  it("fails only the decoder whose picture cannot be restarted", () => {
    const first = fakeWorker(), second = fakeWorker();
    const workers = [first.worker, second.worker];
    let built = 0;
    const host = createDecodeHost(() => workers[built++]!);
    const one = hooks(), two = hooks();
    host.create(one, { encoding: 0, canvas: fakeCanvas() });
    host.create(two, { encoding: 0, canvas: fakeCanvas(), freshCanvas: fakeCanvas });
    first.worker.onerror?.({ message: "crash" } as ErrorEvent);
    expect(one.onFailed).toHaveBeenCalledExactlyOnceWith("decode_error");
    expect(two.onFailed).not.toHaveBeenCalled();
    expect(two.onCanvasReplaced).toHaveBeenCalledOnce();
    host.close();
  });

  it("hands a canvas back to the page, transferred", async () => {
    const { worker, posted, reply } = fakeWorker();
    const host = createDecodeHost(() => worker);
    const offscreen = {} as OffscreenCanvas;
    const decoder = host.create(hooks(), { encoding: 0, canvas: offscreen });
    const pending = decoder.detach();
    const detach = posted.find(({ request }) => request.type === "detach")?.request;
    expect(detach).toEqual({ type: "detach", decoder: 1 });
    reply({ type: "detached", decoder: 1, canvas: offscreen });
    await expect(pending).resolves.toBe(offscreen);
    host.close();
  });

  it("closes only its own decoder", () => {
    const { worker, posted } = fakeWorker();
    const host = createDecodeHost(() => worker);
    const one = host.create(hooks(), { encoding: 0 });
    host.create(hooks(), { encoding: 0 });
    one.close();
    expect(posted.at(-1)?.request).toEqual({ type: "close-decoder", decoder: 1 });
    host.close();
    expect(worker.terminate).toHaveBeenCalledOnce();
    expect(posted.at(-1)?.request).toEqual({ type: "close" });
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
      worker.onmessage?.({ data: { type: "consumed", decoder: 1, id } } as MessageEvent<DecodeResponse>);
    },
  };
}

it("bounds a stalled decoder by message count and bytes while another flows", () => {
  for (let lifetime = 0; lifetime < 50; lifetime++) {
    const size = lifetime % 2 === 0 ? 64 * 1024 : MAX_DECODE_BYTES / 2;
    const blocked = pausedWorker(), healthy = pausedWorker();
    const seen = { ...hooks(), onOverload: vi.fn() };
    const blockedHost = createDecodeHost(() => blocked.worker);
    const healthyHost = createDecodeHost(() => healthy.worker);
    const decoder = blockedHost.create(seen, { encoding: 0 });
    const other = healthyHost.create(hooks(), { encoding: 0 });
    for (let i = 0; i < 50; i++) {
      const frame = { ...viewerFrame(), sequence: i, message: new ArrayBuffer(size) };
      decoder.decode(frame);
      if (i < 2) expect(frame.message.byteLength).toBe(0);
      other.decode({ ...viewerFrame(), sequence: i });
      healthy.consume();
      expect(blocked.buffers.size).toBeLessThanOrEqual(MAX_DECODE_MESSAGES);
      expect(blocked.bytes()).toBeLessThanOrEqual(MAX_DECODE_BYTES);
      expect(healthy.bytes()).toBe(0);
    }
    expect(blocked.buffers.size).toBe(size < MAX_DECODE_BYTES / 2 ? MAX_DECODE_MESSAGES : 2);
    expect(seen.onOverload).toHaveBeenCalledOnce();
    blockedHost.close(); healthyHost.close();
    for (const closed of [blocked, healthy]) {
      expect(closed.bytes()).toBe(0);
      expect(closed.worker.terminate).toHaveBeenCalledOnce();
      expect(closed.worker.onmessage).toBeNull();
      expect(closed.worker.onerror).toBeNull();
    }
  }
});

it("takes a whole host batch at once: the frames a late one held back need no keyframe", () => {
  const { worker, posted } = fakeWorker(), seen = { ...hooks(), onTrouble: vi.fn() };
  const host = createDecodeHost(() => worker);
  const decoder = host.create(seen, { encoding: 0 });
  // The page hands over a batch in one go: the worker answers none of it meanwhile.
  for (let i = 0; i < MAX_FRAME_BATCH_RECORDS; i++) {
    decoder.decode({ ...viewerFrame(), sequence: i, keyframe: i === 0 });
  }
  expect(posted).toHaveLength(MAX_FRAME_BATCH_RECORDS);
  expect(seen.onKeyframeNeeded).not.toHaveBeenCalled();
  expect(seen.onTrouble).not.toHaveBeenCalled();
  host.close();
});

it("takes the largest batch the host may send, whatever its frames weigh", () => {
  for (const sizes of [[1.5, 1.5, 1.5], [2, 2, 2, 1.9], Array.from({ length: 32 }, () => 0.24)]) {
    const { worker, posted } = fakeWorker(), seen = { ...hooks(), onTrouble: vi.fn() };
    const host = createDecodeHost(() => worker);
    const decoder = host.create(seen, { encoding: 0 });
    sizes.forEach((mib, sequence) => decoder.decode({ ...viewerFrame(), sequence,
      keyframe: sequence === 0, message: new ArrayBuffer(Math.floor(mib * 1024 * 1024)) }));
    expect(posted).toHaveLength(sizes.length);
    expect(seen.onTrouble).not.toHaveBeenCalled();
    host.close();
  }
  expect(MAX_DECODE_BYTES).toBeGreaterThanOrEqual(FRAME_BATCH_MAX_BYTES);
});

it("plays on through an info that changes nothing for the decoder", () => {
  const { worker, posted } = fakeWorker(), seen = hooks();
  const host = createDecodeHost(() => worker);
  const decoder = host.create(seen, { encoding: 0 });
  const frames = () => posted.filter(({ request }) => request.type === "frame").length;
  decoder.configure(info);
  decoder.decode({ ...viewerFrame(), sequence: 1 });
  // The sharer turned its sound on and aims for another bitrate: no keyframe comes with that.
  decoder.configure({ ...info, sound: true,
    encodings: [{ ...info.encodings[0]!, bitrateKbps: 900 }] });
  decoder.decode({ ...viewerFrame(), sequence: 2, keyframe: false });
  expect(frames()).toBe(2);
  expect(seen.onKeyframeNeeded).not.toHaveBeenCalled();
  // Another size does start at a keyframe.
  decoder.configure({ ...info, encodings: [{ ...info.encodings[0]!, width: 1_280, height: 720 }] });
  decoder.decode({ ...viewerFrame(), sequence: 3, keyframe: false });
  expect(frames()).toBe(2);
  expect(seen.onKeyframeNeeded).toHaveBeenCalledOnce();
  host.close();
});

it("starts a restarted worker with an empty inbox, and the next keyframe goes to it", () => {
  const first = fakeWorker(), second = fakeWorker();
  const workers = [first.worker, second.worker];
  let built = 0;
  const seen = { ...hooks(), onTrouble: vi.fn() };
  const host = createDecodeHost(() => workers[built++]!);
  const decoder = host.create(seen, { encoding: 0, canvas: fakeCanvas(), freshCanvas: fakeCanvas });
  decoder.configure(info);
  for (let i = 0; i < MAX_DECODE_MESSAGES; i++) {
    decoder.decode({ ...viewerFrame(), sequence: i });
  }
  first.worker.onerror?.({ message: "crash" } as ErrorEvent);
  expect(seen.onTrouble).toHaveBeenCalledExactlyOnceWith({ errors: 1, dropped: 0 });
  decoder.decode({ ...viewerFrame(), sequence: MAX_DECODE_MESSAGES, keyframe: true });
  expect(second.posted.filter(({ request }) => request.type === "frame")).toHaveLength(1);
  host.close();
});

it("resumes at a keyframe after worker-inbox overflow, with one coalesced request", () => {
  const stalled = pausedWorker(), seen = hooks();
  const host = createDecodeHost(() => stalled.worker);
  const decoder = host.create(seen, { encoding: 0 });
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
  host.close();
});
