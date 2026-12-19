import { readFileSync } from "node:fs";

import { Channel, invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { encodeFrameBatch, encodeFrameMessage, type FrameHeader } from "./screenShareFrame";
import {
  DEFAULT_WATCH_WANT,
  closeScreenShareFrames,
  getNativeSharePreview,
  getScreenShareSettings,
  getScreenShareState,
  MAX_HELD_MESSAGES,
  parseScreenShareState,
  parseSharerEvent,
  parseViewerEvent,
  reportMediaStats,
  startPublication,
  subscribe,
  type ShareSettings,
  type SharerHandlers,
  type StreamPeer,
  type WatchHandlers,
} from "./screenShareBridge";

vi.mock("@tauri-apps/api/core", () => {
  class FakeChannel {
    static instances: FakeChannel[] = [];
    id: number;
    onmessage: (message: unknown) => void = () => undefined;
    constructor() {
      this.id = 70 + FakeChannel.instances.length;
      FakeChannel.instances.push(this);
    }
  }
  return { invoke: vi.fn(), Channel: FakeChannel };
});

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

function channel(index: number): { id: number; send(message: unknown): void } {
  const instance = (
    Channel as unknown as { instances: Array<{ id: number; onmessage: (m: unknown) => void }> }
  ).instances[index];
  if (instance === undefined) throw new Error(`no channel ${index} was opened`);
  return { id: instance.id, send: (message) => instance.onmessage(message) };
}

const SHARER: StreamPeer = { accountId: "a".repeat(64), deviceId: "b".repeat(64) };
const GENERATION = "18446744073709551615";

it("reads only the active native publication and rejects malformed sample sizes", async () => {
  const source = { surface: "window", title: "Godot", number: null, width: 800, height: 600, nv12: null };
  vi.mocked(invoke).mockResolvedValueOnce(source);
  await expect(getNativeSharePreview(GENERATION)).resolves.toEqual(source);
  expect(invoke).toHaveBeenCalledWith("screen_share_native_preview", { generation: GENERATION });
  vi.mocked(invoke).mockResolvedValueOnce({ ...source, nv12: "AAAA" });
  await expect(getNativeSharePreview(GENERATION)).rejects.toThrow();
  await expect(getNativeSharePreview("0")).rejects.toThrow();
});
const ENCODER = {
  encodings: [
    { id: 0, codecString: "avc1.640028", hardwareAsked: true, hardwareSupported: true },
  ],
  cameraFrames: "page" as const,
};

const settings: ShareSettings = {
  quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
  stream: { codec: "h264_annexb", width: 1_920, height: 1_080, fps: 30, audio: false, low: false },
};

const frameHeader = (sequence: number, track: FrameHeader["track"] = "screen"): FrameHeader => ({
  keyframe: sequence === 1,
  codec: "h264_annexb",
  track,
  encoding: 0,
  temporal: 0,
  generation: 5n,
  sequence,
  timestampUs: sequence * 33_000,
  captureUnixUs: 1_700_000_000_000_000 + sequence,
});

const stateFixture = {
  live: [
    {
      track: "camera",
      generation: "5",
      quality: { resolution: "p720", frameRate: 30, bestFor: "motion" },
      stream: { codec: "h264_annexb", width: 1_280, height: 720, fps: 30, audio: false, low: true },
      viewers: [{ peer: SHARER, parent: null, depth: 1 }],
    },
  ],
  watching: [{ sharer: SHARER, track: "screen" }],
  streams: [
    {
      sharer: SHARER,
      track: "screen",
      info: {
        generation: GENERATION,
        sound: true,
        encodings: [
          {
            id: 0,
            codec: "h264_annexb",
            width: 1_920,
            height: 1_080,
            fps: 30,
            bitrateKbps: 2_500,
            temporalLayers: 0,
          },
        ],
      },
    },
  ],
};

const settingsFixture = {
  helpRelay: true,
  privacyMode: false,
  uploadEstimateBps: 10_000_000,
  capture: "webview",
  streamAudio: true,
  streamVolume: { gainPercent: 100, muted: false },
  presets: [
    {
      resolution: "p720",
      frameRate: 15,
      maxWidth: 1_280,
      maxHeight: 720,
      targetBps: 2_500_000,
      sharpTextBps: 1_500_000,
      directViewers: 3,
    },
  ],
  cameraEncodings: [
    { id: 0, width: 1_280, height: 720, fps: 30, targetBps: 2_500_000, floorBps: 1_250_000 },
    { id: 1, width: 320, height: 180, fps: 15, targetBps: 150_000, floorBps: 75_000 },
  ],
  camera: false,
  picker: "system",
  nativeCapture: null,
};

const invokeMock = vi.mocked(invoke);

/** The page's frames channel, opened once by the first subscribe test. */
let openFrames: { send(message: unknown): void } | null = null;

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
  (
    Channel as unknown as { instances: unknown[] }
  ).instances.length = 0;
});

afterEach(() => {
  vi.clearAllMocks();
});

describe("parsers", () => {
  it("reads the state's publications, subscriptions and streams", () => {
    const state = parseScreenShareState(stateFixture);
    expect(state.live[0]?.track).toBe("camera");
    expect(state.live[0]?.stream.low).toBe(true);
    expect(state.watching).toEqual([{ sharer: SHARER, track: "screen" }]);
    expect(state.streams[0]?.track).toBe("screen");
    expect(state.streams[0]?.info.encodings[0]?.bitrateKbps).toBe(2_500);
    expect(getScreenShareState).toBeDefined();
    expect(() =>
      parseScreenShareState({ ...stateFixture, extra: true }),
    ).toThrow();
    expect(() =>
      parseScreenShareState({
        ...stateFixture,
        live: [{ ...stateFixture.live[0], stream: { ...stateFixture.live[0].stream, low: undefined } }],
      }),
    ).toThrow("low");
  });

  it("reads the settings with the camera's encodings", async () => {
    invokeMock.mockResolvedValueOnce(settingsFixture);
    const settings = await getScreenShareSettings();
    expect(settings.cameraEncodings.map((encoding) => encoding.id)).toEqual([0, 1]);
    invokeMock.mockResolvedValueOnce({ ...settingsFixture, cameraEncodings: [] });
    // An empty list parses: the page then offers no camera until the host names its encodings.
    expect((await getScreenShareSettings()).cameraEncodings).toEqual([]);
  });

  it("reads a sharer's events with their encoding, and refuses a malformed one", () => {
    expect(parseSharerEvent({
      type: "targets",
      encoding: 0,
      bitrateBps: 2_500_000,
      fps: 30,
      resolution: "p1080",
    })).toEqual({
      type: "targets",
      encoding: 0,
      bitrateBps: 2_500_000,
      fps: 30,
      resolution: "p1080",
    });
    expect(parseSharerEvent({ type: "keyframe_wanted", encoding: 1 })).toEqual({
      type: "keyframe_wanted",
      encoding: 1,
    });
    expect(parseSharerEvent({ type: "keyframe_wanted" })).toBeNull();
    expect(parseSharerEvent({ type: "targets", encoding: 2, bitrateBps: 1, fps: 30, resolution: "p720" })).toBeNull();
  });

  it("reads a native capture's stats event, and refuses one with an unknown way", () => {
    const stats = {
      type: "native_stats",
      windowMs: 10_000,
      captured: 600,
      encoded: 600,
      repeated: 0,
      sent: 598,
      way: "crop",
      encoder: "hardware",
    };
    expect(parseSharerEvent(stats)).toEqual(stats);
    expect(parseSharerEvent({ ...stats, way: "gdi" })).toBeNull();
    expect(parseSharerEvent({ ...stats, extra: 1 })).toBeNull();
  });

  it("reads a subscription's events", () => {
    expect(parseViewerEvent({ type: "info", info: stateFixture.streams[0]!.info })).toEqual({
      type: "info",
      info: stateFixture.streams[0]!.info,
    });
    expect(parseViewerEvent({ type: "ended", reason: "stream_ended" })).toEqual({
      type: "ended",
      reason: "stream_ended",
    });
    expect(parseViewerEvent({ type: "serving", generation: "7", encoding: 1, reason: 1 }))
      .toEqual({ type: "serving", generation: "7", encoding: 1, reason: 1 });
    expect(parseViewerEvent({ type: "serving", generation: "7", encoding: null, reason: 2 }))
      .toEqual({ type: "serving", generation: "7", encoding: null, reason: 2 });
    expect(parseViewerEvent({ type: "serving", generation: "7", encoding: 3, reason: 1 }))
      .toBeNull();
    expect(parseViewerEvent({ type: "ended", reason: "somewhere" })).toBeNull();
  });
});

describe("publishing", () => {
  it("sends one batch of frames and answers one outcome per record", async () => {
    invokeMock.mockResolvedValueOnce({ generation: "12" });
    invokeMock.mockResolvedValueOnce(["accepted", "dropped"]);
    const handlers: SharerHandlers = {
      onTargets: vi.fn(),
      onKeyframeWanted: vi.fn(),
      onNotice: vi.fn(),
      onViewers: vi.fn(),
      onEnded: vi.fn(),
    };
    const handle = await startPublication("screen", settings, handlers, ENCODER);
    expect(handle.track).toBe("screen");
    const first = encodeFrameMessage(frameHeader(1), new Uint8Array([1]));
    const second = encodeFrameMessage({ ...frameHeader(2), encoding: 1 }, new Uint8Array([2]));
    await expect(handle.push([first, second])).resolves.toEqual(["accepted", "dropped"]);
    expect(invokeMock).toHaveBeenCalledWith("screen_share_start", {
      track: "screen",
      settings: {
        quality: settings.quality,
        stream: settings.stream,
      },
      events: expect.anything(),
      encoder: ENCODER,
    });
    expect(invokeMock).toHaveBeenLastCalledWith("screen_share_push_frames", expect.any(ArrayBuffer));
    const sent = invokeMock.mock.calls.at(-1)?.[1] as ArrayBuffer;
    const batch = encodeFrameBatch(0, []);
    expect(sent.byteLength).toBeGreaterThan(batch.byteLength);
  });

  it("sends no invoke for an empty batch", async () => {
    invokeMock.mockResolvedValueOnce({ generation: "12" });
    const handle = await startPublication("camera", settings, {
      onTargets: vi.fn(),
      onKeyframeWanted: vi.fn(),
      onNotice: vi.fn(),
      onViewers: vi.fn(),
      onEnded: vi.fn(),
    }, ENCODER);
    await expect(handle.push([])).resolves.toEqual([]);
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it("carries the camera's low flag to the host", async () => {
    invokeMock.mockResolvedValueOnce({ generation: "12" });
    await startPublication(
      "camera",
      { ...settings, stream: { ...settings.stream, low: true } },
      {
        onTargets: vi.fn(),
        onKeyframeWanted: vi.fn(),
        onNotice: vi.fn(),
        onViewers: vi.fn(),
        onEnded: vi.fn(),
      },
      ENCODER,
    );
    const [command, argument] = invokeMock.mock.calls[0] ?? [];
    expect(command).toBe("screen_share_start");
    expect((argument as { settings: ShareSettings }).settings.stream.low).toBe(true);
  });

  it("sends an already-laid-out batch untouched", async () => {
    invokeMock.mockResolvedValueOnce({ generation: "12" });
    invokeMock.mockResolvedValueOnce(["accepted"]);
    const handle = await startPublication("camera", settings, {
      onTargets: vi.fn(),
      onKeyframeWanted: vi.fn(),
      onNotice: vi.fn(),
      onViewers: vi.fn(),
      onEnded: vi.fn(),
    }, ENCODER);
    const batch = encodeFrameBatch(7, [
      { subscription: 0, message: encodeFrameMessage(frameHeader(1), new Uint8Array([1])) },
    ]);
    await expect(handle.pushBatch(batch)).resolves.toEqual(["accepted"]);
    expect(invokeMock).toHaveBeenLastCalledWith("screen_share_push_frames", batch);
  });
});

describe("the 10 s stats line", () => {
  const line = {
    track: "screen" as const, encoding: 0, captureFps: 0, encodeFps: 29.97, encodeMs: 4.3,
    bitrateBps: 2_500_000.5, keyframes: 0, droppedFrames: 0, deliveredWidth: 1_280,
    deliveredHeight: 720, askedWidth: 0, askedHeight: 0, droppedEncoderQueue: 0,
    droppedPipeline: 0, droppedHost: 0, bitsPerPixel: 0.08, receivedFps: 28.1, decodedFps: 27.4,
    delayMs: 310, frozenMs: 2_400, frozenCount: 1, path: "relay" as const,
    keyframesAsked: 2, keyframesAnswered: 1, keyframeWaitMs: 812.4, decoderErrors: 1,
    droppedDecode: 3, droppedBatches: 1, rewatches: 1,
  };

  /** The host refuses a line with a key missing, a key it does not know or a fraction. */
  it("carries exactly the keys the host's DTO takes, whole where it wants whole numbers", async () => {
    await reportMediaStats(line);
    const dto = readFileSync(
      new URL("../../src-tauri/src/state/screen_share/dto.rs", import.meta.url), "utf8");
    const body = /pub struct MediaStatsInput \{([^}]*)\}/u.exec(dto)![1]!;
    const fields = [...body.matchAll(/^ {4}([a-z_]+): ([A-Za-z0-9<>]+),$/gmu)].map(
      ([, name, type]) => ({ type: type!,
        key: name!.replace(/_([a-z])/gu, (_, letter: string) => letter.toUpperCase()) }));
    expect(fields.length).toBeGreaterThan(20);
    const sent = (invokeMock.mock.calls.at(-1)![1] as { stats: Record<string, unknown> }).stats;
    expect(Object.keys(sent).sort()).toEqual(fields.map(({ key }) => key).sort());
    for (const { key, type } of fields) {
      if (!/^(?:Option<)?u(?:8|16|32)/u.test(type)) continue;
      expect(sent[key] === null || Number.isInteger(sent[key]), key).toBe(true);
    }
    expect(sent).toMatchObject({ encodeFps: 30, receivedFps: 28, decodedFps: 27, frozenMs: 2_400,
      keyframeWaitMs: 812, askedWidth: 1, askedHeight: 1, path: "relay" });
  });

  it("stays inside the host's bounds and says zero for what a publisher has none of", async () => {
    const publisher = { ...line, encodeFps: 1_000, bitsPerPixel: Number.NaN, deliveredWidth: null,
      keyframesAsked: undefined, rewatches: undefined };
    await reportMediaStats(publisher);
    const sent = (invokeMock.mock.calls.at(-1)![1] as { stats: Record<string, unknown> }).stats;
    expect(sent).toMatchObject({ encodeFps: 240, bitsPerPixel: 0, deliveredWidth: null,
      deliveredHeight: null, keyframesAsked: 0, rewatches: 0 });
  });
});

describe("subscribing", () => {
  it("sends the decoder's highest H.264 level on every subscribe", async () => {
    invokeMock.mockResolvedValueOnce(null).mockResolvedValueOnce({ subscription: 9 });
    const handle = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 51, {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    });
    expect(invokeMock).toHaveBeenCalledWith("screen_share_subscribe", expect.objectContaining({
      h264Level: 51,
    }));
    await handle.stop();
    closeScreenShareFrames();
  });

  it("opens one frames channel, demultiplexes a batch and acknowledges it once", async () => {
    invokeMock
      .mockResolvedValueOnce(null) // screen_share_open_frames
      .mockResolvedValueOnce({ subscription: 3 }) // subscribe A
      .mockResolvedValueOnce({ subscription: 4 }); // subscribe B
    const a = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    } satisfies WatchHandlers;
    const b = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    } satisfies WatchHandlers;
    const handleA = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, a);
    const handleB = await subscribe(SHARER, "camera", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, b);
    expect(handleA.subscription).toBe(3);
    expect(handleB.subscription).toBe(4);
    const frames = channel(0);
    openFrames = frames;
    expect(invokeMock).toHaveBeenCalledWith("screen_share_open_frames", { frames: expect.anything() });
    expect(
      invokeMock.mock.calls.filter(([command]) => command === "screen_share_open_frames"),
    ).toHaveLength(1);

    // An event names its subscription.
    frames.send({ subscription: 3, event: { type: "notice", notice: "catching_up" } });
    await Promise.resolve();
    await Promise.resolve();
    expect(a.onNotice).toHaveBeenCalledWith("catching_up");
    expect(b.onNotice).not.toHaveBeenCalled();

    // One batch carries a frame for each subscription; each goes to its own handler, and the
    // page acknowledges the batch once, after both.
    const first = encodeFrameMessage(frameHeader(1), new Uint8Array([1]));
    const second = encodeFrameMessage(frameHeader(1, "camera"), new Uint8Array([2]));
    frames.send(
      encodeFrameBatch(7, [
        { subscription: 3, message: first },
        { subscription: 4, message: second },
      ]),
    );
    await Promise.resolve();
    await Promise.resolve();
    expect(a.onFrame).toHaveBeenCalledOnce();
    expect(b.onFrame).toHaveBeenCalledOnce();
    expect(a.onFrame.mock.calls[0]?.[0].track).toBe("screen");
    expect(b.onFrame.mock.calls[0]?.[0].track).toBe("camera");
    const ack = invokeMock.mock.calls.filter(([command]) => command === "screen_share_ack_frames");
    expect(ack).toHaveLength(1);
    expect(ack[0]?.[1]).toEqual({
      batch: 7,
      queues: [
        { subscription: 3, queued: 0, decoded: 1 },
        { subscription: 4, queued: 0, decoded: 1 },
      ],
    });
  });

  it("delivers only records it can read, each as its own message", async () => {
    invokeMock.mockResolvedValueOnce({ subscription: 3 });
    const handlers = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    } satisfies WatchHandlers;
    await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, handlers);
    const frames = openFrames!;
    const good = encodeFrameMessage(frameHeader(1), new Uint8Array([1, 2, 3]));
    const bad = encodeFrameMessage(frameHeader(2), new Uint8Array([4]));
    new Uint8Array(bad)[0] = 0; // a frame-message version this page does not know
    frames.send(
      encodeFrameBatch(8, [
        { subscription: 3, message: good },
        { subscription: 3, message: bad },
      ]),
    );
    await Promise.resolve();
    await Promise.resolve();
    expect(handlers.onFrame).toHaveBeenCalledOnce();
    const frame = handlers.onFrame.mock.calls[0]?.[0];
    expect(frame?.message.byteLength).toBe(good.byteLength);
    expect([...new Uint8Array(frame!.message, frame!.payloadOffset)]).toEqual([1, 2, 3]);
    const asked = invokeMock.mock.calls.filter(
      ([command]) => command === "screen_share_request_keyframe",
    );
    expect(asked).toHaveLength(1);
    expect(asked[0]?.[1]).toEqual({ subscription: 3 });
    const ack = invokeMock.mock.calls.find(([command]) => command === "screen_share_ack_frames");
    expect(ack?.[1]).toEqual({
      batch: 8,
      queues: [{ subscription: 3, queued: 0, decoded: 1 }],
    });
  });

  it("reports a decoder queue in the next acknowledgement, and asks for a keyframe", async () => {
    invokeMock
      .mockResolvedValueOnce({ subscription: 3 })
      .mockResolvedValueOnce(null);
    const handlers: WatchHandlers = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    };
    const handle = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, handlers);
    handle.reportDecoder(4);
    const frames = openFrames!;
    frames.send(
      encodeFrameBatch(2, [
        { subscription: 3, message: encodeFrameMessage(frameHeader(1), new Uint8Array([1])) },
      ]),
    );
    await Promise.resolve();
    await Promise.resolve();
    const ack = invokeMock.mock.calls.find(([command]) => command === "screen_share_ack_frames");
    expect(ack?.[1]).toEqual({
      batch: 2,
      queues: [{ subscription: 3, queued: 4, decoded: 1 }],
    });
    await handle.requestKeyframe();
    expect(invokeMock).toHaveBeenLastCalledWith("screen_share_request_keyframe", {
      subscription: 3,
    });
  });

  it("reports the decoder's drawn pictures with the queue", async () => {
    invokeMock
      .mockResolvedValueOnce({ subscription: 3 })
      .mockResolvedValueOnce(null);
    const handlers: WatchHandlers = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    };
    const handle = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40,
      handlers);
    handle.reportDecoder(2, 9);
    openFrames!.send(
      encodeFrameBatch(2, [
        { subscription: 3, message: encodeFrameMessage(frameHeader(1), new Uint8Array([1])) },
      ]),
    );
    await Promise.resolve();
    await Promise.resolve();
    const ack = invokeMock.mock.calls.find(([command]) => command === "screen_share_ack_frames");
    expect(ack?.[1]).toEqual({
      batch: 2,
      queues: [{ subscription: 3, queued: 2, decoded: 9 }],
    });
  });

  it("stops a subscription without touching the other", async () => {
    invokeMock
      .mockResolvedValueOnce({ subscription: 3 })
      .mockResolvedValueOnce({ subscription: 4 })
      .mockResolvedValueOnce(null);
    const handlers = () => ({
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    });
    const a = handlers();
    const b = handlers();
    const handleA = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, a);
    await subscribe(SHARER, "camera", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, b);
    const frames = openFrames!;
    await handleA.stop();
    expect(invokeMock).toHaveBeenLastCalledWith("screen_share_unsubscribe", { subscription: 3 });
    frames.send(
      encodeFrameBatch(1, [
        { subscription: 3, message: encodeFrameMessage(frameHeader(1), new Uint8Array([1])) },
      ]),
    );
    await Promise.resolve();
    await Promise.resolve();
    expect(a.onFrame).not.toHaveBeenCalled();
  });

  it("acknowledges a batch it cannot read and asks every subscription for a keyframe", async () => {
    invokeMock
      .mockResolvedValueOnce({ subscription: 3 })
      .mockResolvedValueOnce({ subscription: 4 });
    const handlers = () => ({
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    });
    await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, handlers());
    await subscribe(SHARER, "camera", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, handlers());
    const frames = openFrames!;
    const bad = new Uint8Array(
      encodeFrameBatch(9, [
        { subscription: 3, message: encodeFrameMessage(frameHeader(1), new Uint8Array([1])) },
      ]),
    );
    // The record's length runs past the batch: no record of it can be read.
    bad[12] = 255;
    frames.send(bad.buffer);
    await Promise.resolve();
    await Promise.resolve();
    const ack = invokeMock.mock.calls.find(([command]) => command === "screen_share_ack_frames");
    expect(ack?.[1]).toEqual({ batch: 9, queues: [] });
    const asked = invokeMock.mock.calls
      .filter(([command]) => command === "screen_share_request_keyframe")
      .map(([, args]) => (args as { subscription: number }).subscription);
    expect(asked.sort()).toEqual([3, 4]);
  });

  it("tells a subscription whose frames it cannot read, beside asking for a keyframe", async () => {
    invokeMock.mockResolvedValueOnce({ subscription: 3 }).mockResolvedValueOnce({ subscription: 4 });
    const handlers = () => ({ onInfo: vi.fn(), onFrame: vi.fn(), onNotice: vi.fn(),
      onEnded: vi.fn(), onUnreadable: vi.fn() });
    const a = handlers(), b = handlers();
    await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, a);
    await subscribe(SHARER, "camera", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, b);
    const broken = encodeFrameMessage(frameHeader(1), new Uint8Array([1]));
    new DataView(broken).setUint8(0, 9);
    openFrames!.send(encodeFrameBatch(1, [{ subscription: 3, message: broken }]));
    expect(a.onUnreadable).toHaveBeenCalledOnce();
    expect(b.onUnreadable).not.toHaveBeenCalled();
    expect(invokeMock).toHaveBeenCalledWith("screen_share_request_keyframe", { subscription: 3 });
  });

  it("reads whether a watch is behind its sharer, and refuses a status without it", async () => {
    invokeMock.mockResolvedValueOnce({ subscription: 3 });
    const handle = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, {
      onInfo: vi.fn(), onFrame: vi.fn(), onNotice: vi.fn(), onEnded: vi.fn(),
    });
    const status = {
      sharer: SHARER, track: "screen", generation: GENERATION, parent: null, depth: 1,
      path: "relay", parentRttMs: 310, measuredBps: 2_000_000, behind: true,
      totals: { receivedFrames: 9, receivedBytes: 9_000, skippedFrames: 1, lateFrames: 0,
        reparents: 0, relayedFrames: 0, relayDropped: 0, relaySkips: 0 },
    };
    invokeMock.mockResolvedValueOnce(status);
    await expect(handle.status()).resolves.toEqual(status);
    invokeMock.mockResolvedValueOnce({ ...status, behind: 1 });
    await expect(handle.status()).rejects.toThrow();
  });

  it("caps the messages it holds for a subscription it has not registered", async () => {
    closeScreenShareFrames();
    invokeMock
      .mockResolvedValueOnce(null) // screen_share_open_frames
      .mockResolvedValueOnce({ subscription: 3 })
      .mockResolvedValueOnce({ subscription: 12 });
    await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    });
    const frames = channel(0);
    for (let sent = 0; sent < MAX_HELD_MESSAGES + 2; sent += 1) {
      frames.send({
        subscription: 12,
        event: { type: "notice", notice: "catching_up" },
      });
    }
    const late = {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    };
    await subscribe(SHARER, "camera", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, late);
    await Promise.resolve();
    await Promise.resolve();
    expect(late.onNotice).toHaveBeenCalledTimes(MAX_HELD_MESSAGES);
  });

  it("opens the frames channel again once when the host's mux is gone", async () => {
    closeScreenShareFrames();
    invokeMock
      .mockResolvedValueOnce(null) // screen_share_open_frames
      .mockRejectedValueOnce({ code: "screen_share_no_frames_channel" }) // subscribe
      .mockResolvedValueOnce(null) // screen_share_open_frames again
      .mockResolvedValueOnce({ subscription: 5 }); // subscribe again
    const handle = await subscribe(SHARER, "screen", DEFAULT_WATCH_WANT, ["h264_annexb"], 40, {
      onInfo: vi.fn(),
      onFrame: vi.fn(),
      onNotice: vi.fn(),
      onEnded: vi.fn(),
    });
    expect(handle.subscription).toBe(5);
    const calls = (command: string) =>
      invokeMock.mock.calls.filter(([called]) => called === command);
    expect(calls("screen_share_open_frames")).toHaveLength(2);
    expect(calls("screen_share_subscribe")).toHaveLength(2);
  });
});
