import { describe, expect, it, vi } from "vitest";

import type { MediaTrack } from "../../bridge/screenShareBridge";

import type {
  EncoderTargets,
  ShareHandle,
  ShareQuality,
  ShareSettings,
  SharerHandlers,
} from "../../bridge/screenShareBridge";

import type { PresetCapability, ScreenShareCapabilities } from "./capabilityProbe";
import { cameraCapture } from "./cameraCapture";
import type { EncodedBatch, EncodeClient, EncodeFrameInput, EncodeHandlers } from "./encodeClient";
import type { EncodeStart } from "./encodeRuntime";
import type { EncodeEncodingStats } from "./encodeRuntime";
import type { EncoderChoice } from "./screenSharePresets";
import { MAX_REFUSED_FRAMES } from "./pushPipeline";
import { encodeFrameBatch, encodeFrameMessage, readFrameBatch } from "../../bridge/screenShareFrame";
import {
  createPublisher,
  STALE_END_GRACE_MS,
  type ShareControllerDependencies,
  type ShareResult,
} from "./shareController";
import { screenCapture } from "./screenCapture";

// The controller runs against fakes for everything the webview and the bridge would do: a
// picker the test answers, tracks that can end, an encoder that records its calls, and a
// share handle.

const H264: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.640028",
  hardwareAcceleration: "prefer-hardware",
};
const VP8: EncoderChoice = {
  codec: "vp8",
  codecString: "vp8",
  hardwareAcceleration: "no-preference",
};

const SIZES = {
  p720: [1_280, 720, 1_500_000, 900_000],
  p1080: [1_920, 1_080, 2_500_000, 1_500_000],
  p1440: [2_560, 1_440, 4_000_000, 2_400_000],
  source: [2_560, 1_440, 4_000_000, 2_400_000],
} as const;

function capabilities(
  encoderOf: (preset: PresetCapability) => EncoderChoice | null = () => H264,
  canCapture = true,
): ScreenShareCapabilities {
  const presets = (Object.keys(SIZES) as Array<keyof typeof SIZES>).flatMap((resolution) =>
    ([15, 30, 60] as const).map((frameRate) => {
      const [maxWidth, maxHeight, targetBps, sharpTextBps] = SIZES[resolution];
      const preset: PresetCapability = {
        resolution,
        frameRate,
        maxWidth,
        maxHeight,
        targetBps,
        sharpTextBps,
        directViewers: 3,
        encoder: null,
      };
      return { ...preset, encoder: encoderOf(preset) };
    }),
  );
  return { canCapture, native: false, presets, decoders: ["h264_annexb", "vp8"], h264Level: 51, cameraPreset: null };
}

const Q1080: ShareQuality = { resolution: "p1080", frameRate: 30, bestFor: "motion" };
const Q720_15: ShareQuality = { resolution: "p720", frameRate: 15, bestFor: "text" };
const Q1440_60: ShareQuality = { resolution: "p1440", frameRate: 60, bestFor: "motion" };

class FakeTrack {
  stopped = false;
  readyState: MediaStreamTrackState = "live";
  contentHint = "";
  constraints: MediaTrackConstraints[] = [];
  private listeners = new Set<() => void>();
  private settingsRead = 0;
  constructor(
    public native: { width: number; height: number },
    public settings: { width?: number; height?: number } = {},
    private deferSettings = false,
  ) {
    this.settings = deferSettings
      ? {}
      : { width: native.width, height: native.height, ...settings };
  }
  addEventListener(_type: string, listener: () => void) {
    this.listeners.add(listener);
  }
  removeEventListener(_type: string, listener: () => void) {
    this.listeners.delete(listener);
  }
  getSettings() {
    if (this.deferSettings && this.settingsRead++ === 0) return {};
    if (this.deferSettings && this.settings.width === undefined) {
      this.settings = { width: this.native.width, height: this.native.height };
    }
    return this.settings;
  }
  async applyConstraints(constraints: MediaTrackConstraints) {
    this.constraints.push(constraints);
    // The capture follows a size cap, never past what the screen has.
    const max = (constraints.width as { max?: number } | undefined)?.max;
    const maxHeight = (constraints.height as { max?: number } | undefined)?.max;
    if (max !== undefined && maxHeight !== undefined) {
      const scale = Math.min(1, max / this.native.width, maxHeight / this.native.height);
      this.settings = {
        width: Math.round(this.native.width * scale),
        height: Math.round(this.native.height * scale),
      };
    }
  }
  stop() {
    this.stopped = true;
    this.readyState = "ended";
  }
  /** The shared window closes, or the user stops sharing. */
  end() {
    this.readyState = "ended";
    for (const listener of [...this.listeners]) listener();
  }
  get listenerCount() {
    return this.listeners.size;
  }
}

class FakeStream {
  constructor(readonly track: FakeTrack | null) {}
  getVideoTracks() {
    return this.track === null ? [] : [this.track];
  }
  getTracks() {
    return this.track === null ? [] : [this.track];
  }
}

function fakeEncoder(workerTrackProcessor = false) {
  const calls: Array<{ call: string; argument?: unknown }> = [];
  let handlers!: EncodeHandlers;
  const client: EncodeClient = {
    start: (input: Omit<EncodeStart, "readable"> & EncodeFrameInput) =>
      void calls.push({ call: "start", argument: input }),
    replaceSource: (input) => void calls.push({ call: "replaceSource", argument: input }),
    setTargets: (targets) => void calls.push({ call: "setTargets", argument: targets }),
    requestKeyframe: (encoding) => void calls.push({ call: "requestKeyframe", argument: encoding }),
    workerCapabilities: async () => ({ trackProcessor: workerTrackProcessor }),
    stop: () => void calls.push({ call: "stop" }),
  };
  return {
    client,
    calls,
    named: (call: string) =>
      calls.filter((each) => each.call === call).map((each) => each.argument),
    bind: (bound: EncodeHandlers) => void (handlers = bound),
    emit: (frame: EncodedBatch) => handlers.onBatch(frame),
    fail: (message = "encoder lost") => handlers.onError(message),
    resize: (encoding: number, size: { width: number; height: number }) =>
      handlers.onResize?.(encoding, size),
  };
}

function frame(
  sequence: number,
  keyframe = false,
  encoding = 0,
  stats: EncodeEncodingStats[] = [],
): EncodedBatch {
  const message = encodeFrameMessage(
    {
      keyframe,
      codec: "h264_annexb",
      track: "screen",
      encoding,
      temporal: 0,
      generation: 1n,
      sequence,
      timestampUs: sequence * 33_333,
      captureUnixUs: 0,
    },
    new Uint8Array(sequence + 1),
  );
  return {
    batch: encodeFrameBatch(0, [{ subscription: 0, message }]),
    frames: [{ encoding, keyframe, sequence, bytes: sequence + 1 }],
    stats,
  };
}

/** A picker the test answers. */
function picker() {
  const asked: DisplayMediaStreamOptions[] = [];
  const answers: Array<{
    resolve: (stream: FakeStream) => void;
    reject: (error: unknown) => void;
  }> = [];
  return {
    asked,
    answers,
    getDisplayMedia: (options: DisplayMediaStreamOptions) => {
      asked.push(options);
      return new Promise<MediaStream>((resolve, reject) => {
        answers.push({
          resolve: (stream) => resolve(stream as unknown as MediaStream),
          reject,
        });
      });
    },
  };
}

function harness(options: {
  caps?: ScreenShareCapabilities;
  encoderStartError?: Error;
  track?: MediaTrack;
  publishesCameraLow?: boolean;
  dual?: boolean;
  workerTrackProcessor?: boolean;
  deferSettings?: boolean;
  preferredCamera?: string | null;
  cameraFallback?: () => void;
} = {}) {
  const pick = picker();
  const order: string[] = [];
  const encoders: Array<ReturnType<typeof fakeEncoder>> = [];
  const timers = new Map<number, { at: number; callback: () => void }>();
  const intervals = new Map<number, { every: number; next: number; callback: () => void }>();
  const reportStats = vi.fn(async () => undefined);
  let nextTimer = 1;
  let now = 0;
  let handlers: SharerHandlers | null = null;
  const handle = {
    track: "screen" as const,
    generation: "18446744073709551615",
    push: vi.fn<ShareHandle["push"]>(async (messages) => messages.map(() => "accepted" as const)),
    pushBatch: vi.fn<ShareHandle["pushBatch"]>(async (batch) =>
      (readFrameBatch(batch)?.records ?? []).map(() => "accepted" as const),
    ),
    update: vi.fn<ShareHandle["update"]>(async () => undefined),
    stop: vi.fn<ShareHandle["stop"]>(async () => undefined),
  } satisfies ShareHandle;
  const backendStart = vi.fn<ShareControllerDependencies["start"]>(async (_settings, given) => {
    order.push("start");
    handlers = given;
    return handle;
  });
  const getUserMedia = (constraints: MediaStreamConstraints) => {
    order.push("camera");
    return pick.getDisplayMedia(constraints as DisplayMediaStreamOptions);
  };
  const controller = createPublisher(options.track ?? "screen",
    options.track === "camera"
      ? cameraCapture({
          getUserMedia: (constraints) => getUserMedia(constraints),
          errorCode: (error) => (error as { code?: string }).code ?? "backend_unavailable",
          preferredCamera: () => options.preferredCamera ?? null,
          cameraFallback: options.cameraFallback,
        })
      : screenCapture({
          arm: async () => void order.push("arm"),
          disarm: async () => void order.push("disarm"),
          getDisplayMedia: (constraints) => {
            order.push("pick");
            return pick.getDisplayMedia(constraints);
          },
          getUserMedia: (constraints) => getUserMedia(constraints),
        }),
    {
    arm: vi.fn(async () => void order.push("arm")),
    disarm: vi.fn(async () => void order.push("disarm")),
    start: backendStart,
    getDisplayMedia: (constraints) => {
      order.push("pick");
      return pick.getDisplayMedia(constraints);
    },
    getUserMedia: (constraints) => getUserMedia(constraints),
    readFrames: vi.fn((track) => ({ track }) as unknown as ReadableStream<VideoFrame>),
    createEncoder: (given) => {
      const encoder = fakeEncoder(options.workerTrackProcessor === true);
      encoder.bind(given);
      if (options.encoderStartError) encoder.client.start = () => { throw options.encoderStartError; };
      encoders.push(encoder);
      return encoder.client;
    },
    errorCode: (error) => (error as { code?: string }).code ?? "backend_unavailable",
    setTimeout: (callback, ms) => {
      const id = nextTimer++;
      timers.set(id, { at: now + ms, callback });
      return id;
    },
    clearTimeout: (id) => void timers.delete(id),
    setInterval: (callback, ms) => {
      const id = nextTimer++;
      intervals.set(id, { every: ms, next: now + ms, callback });
      return id;
    },
    clearInterval: (id) => void intervals.delete(id),
    now: () => now,
    reportStats,
    publishesCameraLow: options.publishesCameraLow === true,
    dualEncoders: async () => options.dual !== false,
  });
  const caps = options.caps ?? capabilities();
  return {
    controller,
    pick,
    order,
    handle,
    backendStart,
    encoders,
    encoder: () => encoders.at(-1) as ReturnType<typeof fakeEncoder>,
    handlers: () => handlers as SharerHandlers,
    timers,
    intervals,
    reportStats,
    advance(ms: number) {
      now += ms;
      for (let guard = 0; guard < 100; guard += 1) {
        const timeout = [...timers].find(([, timer]) => timer.at <= now);
        const interval = [...intervals].find(([, timer]) => timer.next <= now);
        if (timeout === undefined && interval === undefined) break;
        if (timeout !== undefined && (interval === undefined || timeout[1].at <= interval[1].next)) {
          timers.delete(timeout[0]);
          timeout[1].callback();
        } else if (interval !== undefined) {
          interval[1].next += interval[1].every;
          interval[1].callback();
        }
      }
    },
    caps,
    /** Starts a share, and returns the promise of its result. */
    begin(surface: "monitor" | "window" = "monitor", quality: ShareQuality = Q1080) {
      return controller.start({ surface, quality, capabilities: caps });
    },
    /** Starts a share and answers the picker with a capture of `native` size. */
    async goLive(
      quality: ShareQuality = Q1080,
      native = { width: 2_560, height: 1_440 },
      surface: "monitor" | "window" = "monitor",
    ) {
      const track = new FakeTrack(native, {}, options.deferSettings === true);
      const started = controller.start({ surface, quality, capabilities: caps });
      await tick();
      pick.answers.at(-1)?.resolve(new FakeStream(track));
      const result = await started;
      return { track, result };
    },
  };
}

async function tick() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

const targetsOf = (overrides: Partial<EncoderTargets> = {}): EncoderTargets => ({
  encoding: 0,
  bitrateBps: 2_500_000,
  fps: 30,
  resolution: "p1080",
  ...overrides,
});

const failed = (result: ShareResult) => (result.ok ? null : result);

describe("going live", () => {
  it("arms the host, opens the picker under the preset's cap, then goes live", async () => {
    const h = harness();
    const { track, result } = await h.goLive();
    expect(result).toEqual({ ok: true });
    expect(h.order).toEqual(["arm", "pick", "disarm", "start"]);
    expect(h.pick.asked[0]).toEqual({
      video: {
        displaySurface: "monitor",
        frameRate: { ideal: 30, max: 30 },
        width: { max: 1_920 },
        height: { max: 1_080 },
      },
      audio: false,
    });
    // Smooth motion is the default at 30 fps the first time.
    expect(track.contentHint).toBe("motion");
    const state = h.controller.getState();
    expect(state).toMatchObject({
      phase: "live",
      surface: "monitor",
      quality: Q1080,
      generation: "18446744073709551615",
      encoding: {
        codec: "h264_annexb",
        width: 1_920,
        height: 1_080,
        fps: 30,
        bitrateBps: 2_500_000,
        hardware: true,
      },
      ended: null,
      changing: false,
    });
    expect(state.preview).not.toBeNull();
  });

  it("asks a window share for windows, and motion at 60 fps", async () => {
    const h = harness();
    const { track } = await h.goLive(Q1440_60, { width: 2_560, height: 1_440 }, "window");
    expect(h.pick.asked[0]?.video).toMatchObject({
      displaySurface: "window",
      frameRate: { ideal: 60, max: 60 },
      width: { max: 2_560 },
    });
    expect(track.contentHint).toBe("motion");
  });

  it("waits for the capture's settled size instead of encoding at the preset cap", async () => {
    const h = harness({ deferSettings: true });
    const { track, result } = await h.goLive(Q1080, { width: 800, height: 450 }, "window");
    expect(result).toEqual({ ok: true });
    expect(track.native).toEqual({ width: 800, height: 450 });
    const settings = h.backendStart.mock.calls[0]?.[0] as ShareSettings;
    expect(settings.stream).toMatchObject({ width: 800, height: 450 });
  });

  it("tells the share the size the encoder makes of the source, never upscaled", async () => {
    for (const [native, expected] of [
      [{ width: 3_840, height: 2_160 }, [1_920, 1_080]],
      [{ width: 1_366, height: 768 }, [1_366, 768]],
      [{ width: 1_367, height: 769 }, [1_366, 768]],
    ] as const) {
      const h = harness();
      // The picker's capture already follows the cap; the track reports what it delivers.
      await h.goLive(Q1080, native);
      const settings = h.backendStart.mock.calls[0]?.[0] as ShareSettings;
      expect(settings).toEqual({
        quality: Q1080,
        stream: {
          codec: "h264_annexb",
          width: expected[0],
          height: expected[1],
          fps: 30,
          audio: false,
          low: false,
        },
      });
    }
  });

  it("starts the encoder on the capture track's frames with the preset's bitrate", async () => {
    const h = harness();
    const { track } = await h.goLive();
    const [start] = h.encoder().named("start") as Array<
      Omit<EncodeStart, "readable"> & EncodeFrameInput
    >;
    expect(start).toMatchObject({
      encodings: [{
        id: 0,
        choice: H264,
        size: { width: 1_920, height: 1_080 },
        fps: 30,
        bitrateBps: 2_500_000,
      }],
      generation: 18_446_744_073_709_551_615n,
    });
    expect(start !== undefined && "readable" in start ? start.readable : null).toEqual({ track });
  });

  it("is refused at a quality no encoder takes, or where the device cannot capture", async () => {
    const none = harness({ caps: capabilities(() => null) });
    const refused = await none.begin();
    expect(failed(refused)).toEqual({ ok: false, reason: "unsupported" });
    const bare = harness({ caps: capabilities(() => H264, false) });
    expect(
      failed(await bare.begin()),
    ).toEqual({ ok: false, reason: "unsupported" });
    expect(none.order).toEqual([]);
    expect(bare.order).toEqual([]);
    expect(none.controller.getState().phase).toBe("idle");
  });

  it("opens no second picker while one is open or a share is live", async () => {
    const h = harness();
    const first = h.begin();
    await tick();
    expect(h.controller.getState().phase).toBe("picking");
    const second = await h.begin("window");
    expect(failed(second)).toEqual({ ok: false, reason: "busy" });
    expect(h.pick.asked).toHaveLength(1);

    h.pick.answers[0]?.resolve(new FakeStream(new FakeTrack({ width: 1_920, height: 1_080 })));
    await first;
    const third = await h.begin();
    expect(failed(third)).toEqual({ ok: false, reason: "busy" });
    expect(h.pick.asked).toHaveLength(1);
  });
});

describe("a picker or a start that does not end in a share", () => {
  it("takes a cancelled picker for nothing: no share, no error, the host disarmed", async () => {
    const h = harness();
    const started = h.begin();
    await tick();
    h.pick.answers[0]?.reject(new DOMException("Permission denied", "NotAllowedError"));
    expect(failed(await started)).toEqual({ ok: false, reason: "cancelled" });
    expect(h.order).toEqual(["arm", "pick", "disarm"]);
    expect(h.backendStart).not.toHaveBeenCalled();
    expect(h.controller.getState()).toMatchObject({ phase: "idle", ended: null, surface: null });
  });

  it("reports a capture that fails for another reason", async () => {
    for (const [error, name] of [
      [new DOMException("no source", "NotFoundError"), "NotFoundError"],
      [new DOMException("busy", "NotReadableError"), "NotReadableError"],
      [new TypeError("bad constraint"), "TypeError"],
    ] as const) {
      const h = harness();
      const started = h.begin();
      await tick();
      h.pick.answers[0]?.reject(error);
      expect(failed(await started)).toEqual({ ok: false, reason: "capture_failed", name });
      expect(h.controller.getState().phase).toBe("idle");
    }
  });

  it("stops a capture that has no video", async () => {
    const h = harness();
    const started = h.begin();
    await tick();
    const stream = new FakeStream(null);
    h.pick.answers[0]?.resolve(stream);
    expect(failed(await started)).toEqual({
      ok: false,
      reason: "capture_failed",
      name: "NoVideoTrack",
    });
  });

  it("does not open the picker when the host refuses to arm the capture", async () => {
    const h = harness();
    const refused = createPublisher("screen", screenCapture({
      arm: async () => Promise.reject({ code: "app_locked" }),
      disarm: vi.fn(async () => undefined),
      getDisplayMedia: h.pick.getDisplayMedia as never,
      getUserMedia: h.pick.getDisplayMedia as never,
    }), {
      arm: async () => Promise.reject({ code: "app_locked" }),
      disarm: vi.fn(async () => undefined),
      start: h.backendStart,
      getDisplayMedia: h.pick.getDisplayMedia as never,
      getUserMedia: h.pick.getDisplayMedia as never,
      readFrames: vi.fn(),
      createEncoder: vi.fn(),
      errorCode: (error: unknown) => (error as { code: string }).code,
      setTimeout: () => 0,
      clearTimeout: () => undefined,
      setInterval: () => 0,
      clearInterval: () => undefined,
      now: () => 0,
      reportStats: async () => undefined,
    });
    const result = await refused.start({
      surface: "monitor",
      quality: Q1080,
      capabilities: h.caps,
    });
    expect(failed(result)).toEqual({ ok: false, reason: "backend", code: "app_locked" });
    expect(h.pick.asked).toHaveLength(0);
  });

  it("releases the capture when the backend refuses the share", async () => {
    for (const code of [
      "screen_share_not_in_call",
      "screen_share_no_speak_standing",
      "screen_share_already_live",
      "app_locked",
    ]) {
      const h = harness();
      h.backendStart.mockRejectedValueOnce({ code });
      const { track, result } = await h.goLive();
      expect(failed(result)).toEqual({ ok: false, reason: "backend", code });
      expect(track.stopped).toBe(true);
      expect(track.listenerCount).toBe(0);
      expect(h.controller.getState()).toMatchObject({ phase: "idle", ended: null });
      expect(h.encoders).toHaveLength(1);
      expect(h.encoder().named("stop")).toHaveLength(1);
    }
  });

  it("takes back a start when the user stops while the picker is open", async () => {
    const h = harness();
    const started = h.begin();
    await tick();
    await h.controller.stop();
    // The picker cannot be closed from here: the state waits for its answer.
    expect(h.controller.getState().phase).toBe("picking");
    const track = new FakeTrack({ width: 1_920, height: 1_080 });
    h.pick.answers[0]?.resolve(new FakeStream(track));
    expect(failed(await started)).toEqual({ ok: false, reason: "cancelled" });
    expect(track.stopped).toBe(true);
    expect(h.backendStart).not.toHaveBeenCalled();
    expect(h.controller.getState().phase).toBe("idle");
  });

  it("stops the share it just started when the user stops while it starts", async () => {
    const h = harness();
    let finish: (handle: ShareHandle) => void = () => undefined;
    h.backendStart.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    const track = new FakeTrack({ width: 1_920, height: 1_080 });
    const started = h.begin();
    await tick();
    h.pick.answers[0]?.resolve(new FakeStream(track));
    await tick();
    expect(h.controller.getState().phase).toBe("starting");
    await h.controller.stop();
    finish(h.handle);
    expect(failed(await started)).toEqual({ ok: false, reason: "cancelled" });
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(track.stopped).toBe(true);
    expect(h.encoders).toHaveLength(1);
    expect(h.encoder().named("stop")).toHaveLength(1);
    expect(h.controller.getState()).toMatchObject({ phase: "idle", ended: null });
  });

  it("stops the share it just started when the source closes while it starts", async () => {
    const h = harness();
    let finish: (handle: ShareHandle) => void = () => undefined;
    h.backendStart.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    const track = new FakeTrack({ width: 1_920, height: 1_080 });
    const started = h.begin("window");
    await tick();
    h.pick.answers[0]?.resolve(new FakeStream(track));
    await tick();
    track.end();
    finish(h.handle);
    expect(failed(await started)).toEqual({ ok: false, reason: "cancelled" });
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "source_closed" },
    });
  });
});

describe("what the share tells its sharer", () => {
  it("applies the targets: the bitrate, the frame rate, and a size preset's size", async () => {
    const h = harness();
    await h.goLive();
    h.handlers().onTargets(targetsOf({ bitrateBps: 2_125_000, fps: 30 }));
    h.handlers().onTargets(targetsOf({ bitrateBps: 1_000_000, fps: 15, resolution: "p720" }));
    const setTargets = h.encoder().named("setTargets");
    expect(setTargets).toEqual([
      {
        encoding: 0,
        bitrateBps: 2_125_000,
        fps: 30,
        size: { width: 1_920, height: 1_080 },
        choice: H264,
        scale: false,
        bestFor: "motion",
      },
      {
        encoding: 0,
        bitrateBps: 1_000_000,
        fps: 15,
        size: { width: 1_280, height: 720 },
        choice: H264,
        scale: false,
        bestFor: "motion",
      },
    ]);
    expect(h.controller.getState().encoding).toMatchObject({
      width: 1_280,
      height: 720,
      fps: 15,
      bitrateBps: 1_000_000,
    });
  });

  it("tells the viewers a new size, and narrows the capture", async () => {
    const h = harness();
    const { track } = await h.goLive();
    h.handle.update.mockClear();
    h.handlers().onTargets(targetsOf({ bitrateBps: 1_000_000, fps: 15, resolution: "p720" }));
    expect(h.handle.update).toHaveBeenCalledExactlyOnceWith({
      quality: Q1080,
      stream: { codec: "h264_annexb", width: 1_280, height: 720, fps: 30, audio: false, low: false },
    });
    expect(track.constraints.at(-1)).toEqual({
      width: { ideal: 1_280, max: 1_280 },
      height: { ideal: 720, max: 720 },
      frameRate: { max: 15 },
    });
    // The hint stays as the quality's, whatever the frame rate falls to.
    expect(track.contentHint).toBe("motion");
  });

  it("does not tell the viewers again when only the bitrate moves", async () => {
    const h = harness();
    await h.goLive();
    h.handle.update.mockClear();
    h.handlers().onTargets(targetsOf({ bitrateBps: 1_800_000 }));
    expect(h.handle.update).not.toHaveBeenCalled();
  });

  it("makes a keyframe when asked", async () => {
    const h = harness();
    await h.goLive();
    h.handlers().onKeyframeWanted(0);
    expect(h.encoder().named("requestKeyframe")).toHaveLength(1);
  });

  it("shows the viewers and each notice", async () => {
    const h = harness();
    await h.goLive();
    const viewer = { accountId: "a".repeat(64), deviceId: "b".repeat(64) };
    h.handlers().onViewers([viewer]);
    h.handlers().onNotice("path_pressure");
    expect(h.controller.getState().viewers).toEqual([viewer]);
    expect(h.controller.getState().notice).toEqual({ kind: "path_pressure", seq: 1 });
    h.handlers().onNotice("path_pressure");
    expect(h.controller.getState().notice).toEqual({ kind: "path_pressure", seq: 2 });
    h.handlers().onNotice("relay_budget");
    expect(h.controller.getState().notice).toEqual({ kind: "relay_budget", seq: 3 });
  });

  it.each(["listen_standing", "call_left", "app_locked", "stopped"] as const)(
    "ends the share when the backend ends it: %s",
    async (reason) => {
      const h = harness();
      const { track } = await h.goLive();
      h.handlers().onEnded(reason);
      await tick();
      expect(h.encoder().named("stop")).toHaveLength(1);
      expect(track.stopped).toBe(true);
      expect(track.listenerCount).toBe(0);
      expect(h.handle.stop).not.toHaveBeenCalled();
      expect(h.controller.getState()).toMatchObject({
        phase: "idle",
        ended: reason === "stopped" ? null : { reason },
        preview: null,
        encoding: null,
        viewers: [],
      });
    },
  );

  it("ignores what a share that is over tells", async () => {
    const h = harness();
    await h.goLive();
    const handlers = h.handlers();
    handlers.onEnded("call_left");
    await tick();
    const before = h.controller.getState();
    handlers.onTargets(targetsOf({ resolution: "p720" }));
    handlers.onNotice("path_pressure");
    handlers.onViewers([{ accountId: "a".repeat(64), deviceId: "b".repeat(64) }]);
    handlers.onKeyframeWanted(0);
    expect(h.controller.getState()).toBe(before);
    expect(h.encoder().named("setTargets")).toHaveLength(0);
  });
});

describe("pushing frames", () => {
  it("pushes every batch it is handed, in order", async () => {
    const h = harness();
    await h.goLive();
    let release: (outcomes: ("accepted" | "dropped" | "stale")[]) => void = () => undefined;
    h.handle.pushBatch.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    const [first, second, third] = [frame(1, true), frame(2), frame(3)];
    h.encoder().emit(first);
    h.encoder().emit(second);
    h.encoder().emit(third);
    expect(h.handle.pushBatch).toHaveBeenCalledTimes(1);
    const firstBatch = readFrameBatch(h.handle.pushBatch.mock.calls[0]![0]);
    expect(firstBatch?.records).toHaveLength(1);
    release(["accepted"]);
    await tick();
    const pushed = h.handle.pushBatch.mock.calls.map(([batch]) => {
      const read = readFrameBatch(batch);
      return (read?.records ?? []).map((record) => record.messageLength);
    });
    expect(pushed).toEqual([[42], [43], [44]]);
  });

  it("waits for the backend's own end when the frames come back stale", async () => {
    const h = harness();
    const { track } = await h.goLive();
    h.handle.pushBatch.mockResolvedValueOnce(["stale"]);
    h.encoder().emit(frame(1, true));
    await tick();
    h.encoder().emit(frame(2, true));
    await tick();
    expect(h.handle.pushBatch).toHaveBeenCalledTimes(1);
    expect(h.controller.getState().phase).toBe("live");

    h.handlers().onEnded("app_locked");
    await tick();
    expect(h.controller.getState().ended).toEqual({ reason: "app_locked" });
    expect(h.timers.size).toBe(0);
    expect(track.stopped).toBe(true);
  });

  it("ends the share itself when no end comes after stale frames", async () => {
    const h = harness();
    await h.goLive();
    h.handle.pushBatch.mockResolvedValueOnce(["stale"]);
    h.encoder().emit(frame(1, true));
    await tick();
    h.advance(STALE_END_GRACE_MS - 1);
    expect(h.controller.getState().phase).toBe("live");
    h.advance(1);
    await tick();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "call_left" },
    });
  });

  it("takes a push into a call that is over for a stale share", async () => {
    const h = harness();
    await h.goLive();
    h.handle.pushBatch.mockRejectedValueOnce({ code: "screen_share_not_in_call" });
    h.encoder().emit(frame(1, true));
    await tick();
    h.advance(STALE_END_GRACE_MS);
    await tick();
    expect(h.controller.getState().ended).toEqual({ reason: "call_left" });
  });

  it("gives up on an encoder whose frames the share keeps refusing", async () => {
    const h = harness();
    await h.goLive();
    h.handle.pushBatch.mockRejectedValue({ code: "screen_share_invalid_frame" });
    for (let round = 1; round < MAX_REFUSED_FRAMES; round += 1) {
      h.encoder().emit(frame(round, true));
      await tick();
      expect(h.controller.getState().phase).toBe("live");
    }
    expect(h.encoder().named("requestKeyframe")).toHaveLength(MAX_REFUSED_FRAMES - 1);
    h.encoder().emit(frame(99, true));
    await tick();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "encoder_failed" },
    });
    expect(h.handle.stop).toHaveBeenCalledOnce();
  });
});


describe("the 10 s stats", () => {
  it("reports each encoding's window and shows it in the state", async () => {
    const h = harness();
    await h.goLive();
    h.encoder().emit(frame(1, true, 0, [{
      encoding: 0,
      captured: 30,
      encoded: 30,
      repeated: 0,
      droppedQueue: 1,
      encodeMsTotal: 60,
      keyframes: 1,
      bytes: 300_000,
    }]));
    await tick();
    h.advance(10_000);
    expect(h.reportStats).toHaveBeenCalledOnce();
    expect(h.reportStats).toHaveBeenCalledWith(expect.objectContaining({
      track: "screen",
      encoding: 0,
      captureFps: 3,
      encodeFps: 3,
      encodeMs: 2,
      bitrateBps: 240_000,
      keyframes: 1,
      droppedFrames: 1,
      deliveredWidth: 1_920,
      deliveredHeight: 1_080,
      askedWidth: 1_920,
      askedHeight: 1_080,
      droppedEncoderQueue: 1,
      droppedPipeline: 0,
      droppedHost: 0,
      bitsPerPixel: expect.any(Number),
    }));
    expect(h.controller.getState().stats?.[0]).toMatchObject({
      encoding: 0,
      captureFps: 3,
      encodeFps: 3,
      bitrateBps: 240_000,
      droppedEncoderQueue: 1,
      asked: { width: 1_920, height: 1_080 },
    });
    h.advance(10_000);
    expect(h.reportStats).toHaveBeenCalledTimes(2);
  });

  it("stops reporting when the share ends", async () => {
    const h = harness();
    await h.goLive();
    await h.controller.stop();
    h.advance(20_000);
    expect(h.reportStats).not.toHaveBeenCalled();
    expect(h.intervals.size).toBe(0);
  });
});

describe("ending a share", () => {
  it("cleans up capture and the backend when worker startup throws synchronously", async () => {
    const h = harness({ encoderStartError: new DOMException("stream transfer unsupported", "DataCloneError") });
    const pending = h.controller.start({ surface: "monitor", quality: Q1080, capabilities: capabilities() });
    await tick();
    const stream = new FakeStream(new FakeTrack({ width: 1_280, height: 720 }));
    h.pick.answers[0]!.resolve(stream);
    expect(await pending).toEqual({ ok: false, reason: "capture_failed", name: "DataCloneError" });
    expect(stream.getVideoTracks()[0]!.stopped).toBe(true);
    expect(h.encoder().named("stop")).toHaveLength(1);
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.controller.getState().phase).toBe("idle");
  });
  it("stops the encoder, the capture and the share when the encoder fails", async () => {
    const h = harness();
    const { track } = await h.goLive();
    h.encoder().fail("hardware encoder lost");
    await tick();
    expect(h.encoder().named("stop")).toHaveLength(1);
    expect(track.stopped).toBe(true);
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "encoder_failed" },
    });
  });

  it("stops the share when the shared window closes", async () => {
    const h = harness();
    const { track } = await h.goLive(Q1080, { width: 1_600, height: 900 }, "window");
    track.end();
    await tick();
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "source_closed" },
      preview: null,
    });
    // The badge clears with the share; another can start.
    const again = await h.goLive();
    expect(again.result).toEqual({ ok: true });
  });

  it("stops at the user's word, and says nothing of it", async () => {
    const h = harness();
    const { track } = await h.goLive();
    const seen: string[] = [];
    h.controller.subscribe(() => seen.push(h.controller.getState().phase));
    await h.controller.stop();
    expect(seen).toEqual(["stopping", "idle"]);
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.encoder().named("stop")).toHaveLength(1);
    expect(track.stopped).toBe(true);
    expect(h.controller.getState()).toMatchObject({ phase: "idle", ended: null, preview: null });
  });

  it("stops once however many times it is asked, and a stop with no share is nothing", async () => {
    const h = harness();
    await h.controller.stop();
    await h.goLive();
    await Promise.all([h.controller.stop(), h.controller.stop()]);
    await h.controller.stop();
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.encoder().named("stop")).toHaveLength(1);
  });

  it("does not start another share until the last one has stopped", async () => {
    const h = harness();
    await h.goLive();
    let finish: () => void = () => undefined;
    h.handle.stop.mockReturnValueOnce(new Promise<void>((resolve) => (finish = resolve)));
    const stopping = h.controller.stop();
    const refused = await h.begin();
    expect(failed(refused)).toEqual({ ok: false, reason: "busy" });
    finish();
    await stopping;
    expect(h.controller.getState().phase).toBe("idle");
  });

  it("forgets why the last share ended when asked, and at the next start", async () => {
    const h = harness();
    await h.goLive();
    h.handlers().onEnded("listen_standing");
    await tick();
    expect(h.controller.getState().ended).toEqual({ reason: "listen_standing" });
    h.controller.dismissEnded();
    expect(h.controller.getState().ended).toBeNull();

    h.handlers().onEnded("listen_standing");
    const next = harness();
    await next.goLive();
    expect(next.controller.getState().ended).toBeNull();
  });

  it("tells its listeners of each change, and stops telling one that unsubscribed", async () => {
    const h = harness();
    const listener = vi.fn();
    const unsubscribe = h.controller.subscribe(listener);
    await h.goLive();
    const calls = listener.mock.calls.length;
    expect(calls).toBeGreaterThan(2);
    unsubscribe();
    await h.controller.stop();
    expect(listener).toHaveBeenCalledTimes(calls);
  });
});

describe("changing the source", () => {
  it("opens the picker again, keeps the stream going and switches to the new source", async () => {
    const h = harness();
    const { track: first } = await h.goLive(Q1080, { width: 1_920, height: 1_080 });
    const second = new FakeTrack({ width: 1_920, height: 1_080 });
    const changing = h.controller.changeSource();
    await tick();
    expect(h.controller.getState().changing).toBe(true);
    expect(h.pick.asked[1]).toMatchObject({ video: { displaySurface: "monitor" } });
    h.pick.answers[1]?.resolve(new FakeStream(second));
    expect(await changing).toEqual({ ok: true });

    expect(h.encoder().named("replaceSource")).toEqual([{ readable: { track: second } }]);
    expect(first.stopped).toBe(true);
    expect(second.stopped).toBe(false);
    expect(second.contentHint).toBe("motion");
    expect(h.controller.getState()).toMatchObject({ phase: "live", changing: false });
    expect(h.controller.getState().preview).not.toBeNull();
    // The same size: the viewers are not told anything.
    expect(h.handle.update).not.toHaveBeenCalled();
    expect(h.handle.stop).not.toHaveBeenCalled();
  });

  it("tells the viewers when the new source has another size", async () => {
    const h = harness();
    await h.goLive(Q1080, { width: 1_920, height: 1_080 });
    const changing = h.controller.changeSource();
    await tick();
    h.pick.answers[1]?.resolve(new FakeStream(new FakeTrack({ width: 1_280, height: 800 })));
    await changing;
    expect(h.encoder().named("setTargets").at(-1)).toMatchObject({
      size: { width: 1_280, height: 800 },
    });
    expect(h.handle.update).toHaveBeenCalledExactlyOnceWith({
      quality: Q1080,
      stream: { codec: "h264_annexb", width: 1_280, height: 800, fps: 30, audio: false, low: false },
    });
  });

  it("goes on with the old source when the picker is cancelled", async () => {
    const h = harness();
    const { track } = await h.goLive();
    const changing = h.controller.changeSource();
    await tick();
    h.pick.answers[1]?.reject(new DOMException("Permission denied", "NotAllowedError"));
    expect(failed(await changing)).toEqual({ ok: false, reason: "cancelled" });
    expect(track.stopped).toBe(false);
    expect(h.encoder().named("replaceSource")).toHaveLength(0);
    expect(h.controller.getState()).toMatchObject({ phase: "live", changing: false });
  });

  it("opens one picker however many times it is asked", async () => {
    const h = harness();
    await h.goLive();
    const first = h.controller.changeSource();
    const second = await h.controller.changeSource();
    expect(failed(second)).toEqual({ ok: false, reason: "busy" });
    expect(h.pick.asked).toHaveLength(2);
    await tick();
    h.pick.answers[1]?.reject(new DOMException("closed", "NotAllowedError"));
    await first;
  });

  it("is refused where no share is live", async () => {
    const h = harness();
    expect(failed(await h.controller.changeSource())).toEqual({ ok: false, reason: "busy" });
    expect(h.pick.asked).toHaveLength(0);
  });

  it("releases the new source when the share ended while the picker was open", async () => {
    const h = harness();
    await h.goLive();
    const changing = h.controller.changeSource();
    await tick();
    h.handlers().onEnded("call_left");
    await tick();
    const late = new FakeTrack({ width: 1_920, height: 1_080 });
    h.pick.answers[1]?.resolve(new FakeStream(late));
    expect(failed(await changing)).toEqual({ ok: false, reason: "cancelled" });
    expect(late.stopped).toBe(true);
    expect(h.encoder().named("replaceSource")).toHaveLength(0);
  });

  it("follows the new source's end, not the old one's", async () => {
    const h = harness();
    const { track: first } = await h.goLive();
    const second = new FakeTrack({ width: 1_920, height: 1_080 });
    const changing = h.controller.changeSource();
    await tick();
    h.pick.answers[1]?.resolve(new FakeStream(second));
    await changing;
    expect(first.listenerCount).toBe(0);
    first.end();
    await tick();
    expect(h.controller.getState().phase).toBe("live");

    second.end();
    await tick();
    expect(h.controller.getState().ended).toEqual({ reason: "source_closed" });
  });
});

describe("changing the quality", () => {
  it("reconfigures the encoder for the new preset and tells the viewers", async () => {
    const h = harness();
    const { track } = await h.goLive();
    h.handle.update.mockClear();
    const result = await h.controller.setQuality(Q720_15);
    expect(result).toEqual({ ok: true });
    expect(h.encoder().named("setTargets").at(-1)).toEqual({
      encoding: 0,
      bitrateBps: 900_000,
      fps: 15,
      size: { width: 1_280, height: 720 },
      choice: H264,
      scale: false,
      bestFor: "text",
    });
    expect(track.constraints.at(-1)).toEqual({
      width: { ideal: 1_280, max: 1_280 },
      height: { ideal: 720, max: 720 },
      frameRate: { max: 15 },
    });
    expect(h.handle.update).toHaveBeenCalledExactlyOnceWith({
      quality: Q720_15,
      stream: { codec: "h264_annexb", width: 1_280, height: 720, fps: 15, audio: false, low: false },
    });
    expect(h.controller.getState()).toMatchObject({
      phase: "live",
      quality: Q720_15,
      changing: false,
      encoding: { width: 1_280, height: 720, fps: 15, bitrateBps: 900_000 },
      bestFor: "text",
    });
  });

  it("captures a larger size when the new preset is larger", async () => {
    const h = harness();
    const { track } = await h.goLive(Q720_15, { width: 2_560, height: 1_440 });
    expect(h.controller.getState().encoding).toMatchObject({ width: 1_280, height: 720 });
    await h.controller.setQuality(Q1440_60);
    expect(track.contentHint).toBe("motion");
    expect(h.encoder().named("setTargets").at(-1)).toMatchObject({
      fps: 60,
      size: { width: 2_560, height: 1_440 },
    });
    expect(h.controller.getState().encoding).toMatchObject({
      width: 2_560,
      height: 1_440,
      fps: 60,
    });
  });

  it("refuses a quality whose encoder is of another codec, or that no encoder takes", async () => {
    const mixed = harness({
      caps: capabilities((preset) => (preset.resolution === "p1440" ? VP8 : H264)),
    });
    await mixed.goLive();
    expect(failed(await mixed.controller.setQuality(Q1440_60))).toEqual({
      ok: false,
      reason: "unsupported",
    });
    const limited = harness({
      caps: capabilities((preset) => (preset.frameRate === 60 ? null : H264)),
    });
    await limited.goLive();
    expect(failed(await limited.controller.setQuality(Q1440_60))).toEqual({
      ok: false,
      reason: "unsupported",
    });
    expect(mixed.controller.getState().quality).toEqual(Q1080);
    expect(mixed.handle.update).not.toHaveBeenCalled();
  });

  it("does nothing for the quality it has", async () => {
    const h = harness();
    await h.goLive();
    expect(await h.controller.setQuality(Q1080)).toEqual({ ok: true });
    expect(h.encoder().named("setTargets")).toHaveLength(0);
    expect(h.handle.update).not.toHaveBeenCalled();
  });

  it("is refused where no share is live, and while a change is under way", async () => {
    const idle = harness();
    expect(failed(await idle.controller.setQuality(Q720_15))).toEqual({
      ok: false,
      reason: "busy",
    });

    const h = harness();
    await h.goLive();
    let finish: () => void = () => undefined;
    h.handle.update.mockReturnValueOnce(new Promise<void>((resolve) => (finish = resolve)));
    const first = h.controller.setQuality(Q720_15);
    await tick();
    expect(h.controller.getState().changing).toBe(true);
    expect(failed(await h.controller.setQuality(Q1440_60))).toEqual({ ok: false, reason: "busy" });
    expect(failed(await h.controller.changeSource())).toEqual({ ok: false, reason: "busy" });
    finish();
    expect(await first).toEqual({ ok: true });
  });

  it("changes Best for as an update: hint and bitrate mode, no restart", async () => {
    const h = harness();
    const { track } = await h.goLive(Q1440_60, { width: 2_560, height: 1_440 });
    expect(h.controller.getState().bestFor).toBe("motion");
    expect(await h.controller.setBestFor("text")).toEqual({ ok: true });
    expect(h.controller.getState()).toMatchObject({ phase: "live", bestFor: "text" });
    expect(track.contentHint).toBe("detail");
    expect(h.encoder().named("setTargets").at(-1)).toMatchObject({ bestFor: "text" });
    expect(h.backendStart).toHaveBeenCalledTimes(1);
    expect(h.handle.update).toHaveBeenCalledExactlyOnceWith({
      quality: { ...Q1440_60, bestFor: "text" },
      stream: { codec: "h264_annexb", width: 2_560, height: 1_440, fps: 60, audio: false, low: false },
    });
  });

  it("puts the encoder back when the backend refuses the change", async () => {
    const h = harness();
    await h.goLive();
    h.handle.update.mockRejectedValueOnce({ code: "screen_share_invalid_settings" });
    const result = await h.controller.setQuality(Q720_15);
    expect(failed(result)).toEqual({
      ok: false,
      reason: "backend",
      code: "screen_share_invalid_settings",
    });
    expect(h.encoder().named("setTargets").at(-1)).toEqual({
      encoding: 0,
      bitrateBps: 2_500_000,
      fps: 30,
      size: { width: 1_920, height: 1_080 },
      choice: H264,
      scale: false,
      bestFor: "motion",
    });
    expect(h.controller.getState()).toMatchObject({
      quality: Q1080,
      changing: false,
      encoding: { width: 1_920, height: 1_080, fps: 30 },
    });
  });
});

describe("the share's sound", () => {
  async function goLiveWith(
    h: ReturnType<typeof harness>,
    sound: { soundAvailable?: boolean; sound?: boolean },
  ): Promise<ShareResult> {
    const started = h.controller.start({
      surface: "monitor",
      quality: Q1080,
      capabilities: h.caps,
      ...sound,
    });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 1_920, height: 1_080 })));
    return started;
  }

  const audioOf = (settings: unknown) => (settings as ShareSettings).stream.audio;

  it("goes live with sound where the host captures it and it was asked for, never elsewhere", async () => {
    for (const [request, audio] of [
      [{ soundAvailable: true, sound: true }, true],
      [{ soundAvailable: true, sound: false }, false],
      [{ soundAvailable: false, sound: true }, false],
      [{}, false],
    ] as const) {
      const h = harness();
      expect(await goLiveWith(h, request)).toEqual({ ok: true });
      expect(audioOf(h.backendStart.mock.calls[0]?.[0])).toBe(audio);
      expect(h.controller.getState()).toMatchObject({
        sound: audio,
        soundAvailable: "soundAvailable" in request && request.soundAvailable,
      });
    }
  });

  it("turns the sound off and on while live, telling the share each change once", async () => {
    const h = harness();
    await goLiveWith(h, { soundAvailable: true, sound: true });
    expect(await h.controller.setSound(false)).toEqual({ ok: true });
    expect(audioOf(h.handle.update.mock.calls.at(-1)?.[0])).toBe(false);
    expect(h.controller.getState()).toMatchObject({ sound: false, changing: false });
    // The same again is no change.
    expect(await h.controller.setSound(false)).toEqual({ ok: true });
    expect(h.handle.update).toHaveBeenCalledTimes(1);
    expect(await h.controller.setSound(true)).toEqual({ ok: true });
    expect(audioOf(h.handle.update.mock.calls.at(-1)?.[0])).toBe(true);
    expect(h.controller.getState().sound).toBe(true);
  });

  it("goes back when the share refuses, and has no sound where the host cannot capture it", async () => {
    const h = harness();
    await goLiveWith(h, { soundAvailable: true, sound: false });
    h.handle.update.mockRejectedValueOnce({ code: "screen_share_sound_unavailable" });
    expect(failed(await h.controller.setSound(true))).toEqual({
      ok: false,
      reason: "backend",
      code: "screen_share_sound_unavailable",
    });
    expect(h.controller.getState()).toMatchObject({ sound: false, changing: false });

    const quiet = harness();
    await goLiveWith(quiet, {});
    expect(failed(await quiet.controller.setSound(true))).toEqual({
      ok: false,
      reason: "unsupported",
    });
    expect(quiet.handle.update).not.toHaveBeenCalled();
  });

  it("is one change at a time, with a change of quality too, and nothing before going live", async () => {
    const idle = harness();
    expect(failed(await idle.controller.setSound(true))).toEqual({ ok: false, reason: "busy" });

    const h = harness();
    await goLiveWith(h, { soundAvailable: true, sound: true });
    let release: () => void = () => {};
    h.handle.update.mockImplementationOnce(
      () => new Promise<void>((resolve) => (release = resolve)),
    );
    const first = h.controller.setSound(false);
    expect(h.controller.getState()).toMatchObject({ sound: false, changing: true });
    expect(failed(await h.controller.setSound(true))).toEqual({ ok: false, reason: "busy" });
    expect(failed(await h.controller.setQuality(Q720_15))).toEqual({ ok: false, reason: "busy" });
    release();
    expect(await first).toEqual({ ok: true });
    expect(h.controller.getState()).toMatchObject({ sound: false, changing: false });
  });

  it("ends with the share: a new start begins without sound until asked", async () => {
    const h = harness();
    await goLiveWith(h, { soundAvailable: true, sound: true });
    await h.controller.stop();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      sound: false,
      soundAvailable: false,
    });
  });
});

describe("the camera", () => {
  const MAIN = { id: 0, width: 1_280, height: 720, fps: 30, targetBps: 2_500_000, floorBps: 1_250_000 };
  const LOW = { id: 1, width: 320, height: 180, fps: 15, targetBps: 150_000, floorBps: 75_000 };

  function cameraCaps(): ScreenShareCapabilities {
    const caps = capabilities();
    const preset = caps.presets.find((each) => each.resolution === "p720" && each.frameRate === 30);
    return {
      ...caps,
      canCapture: false,
      cameraPreset: preset === undefined ? null : { ...preset, encoder: H264 },
      cameraMain: { encoding: MAIN, encoder: H264 },
      cameraMainSmall: { encoding: { ...MAIN, width: 640, height: 360 }, encoder: H264 },
      cameraLow: { encoding: LOW, encoder: { ...H264, hardwareAcceleration: "prefer-software" } },
    };
  }

  async function cameraLive(native = { width: 360, height: 640 }) {
    const h = harness({ caps: cameraCaps(), track: "camera" });
    const track = new FakeTrack(native);
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    return { h, track, result: await started };
  }

  it("starts a screen at the Sharp text column when it is chosen", async () => {
    const h = harness();
    await h.goLive({ ...Q1080, bestFor: "text" });
    const [start] = h.encoder().named("start") as Array<{
      encodings: Array<{ id: number; bitrateBps: number }>;
    }>;
    expect(start?.encodings[0]?.bitrateBps).toBe(1_500_000);
  });

  it("caps a camera's main at 640x360 when the host asks for the small shape", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera", publishesCameraLow: true, dual: true });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    h.handlers().onTargets({
      encoding: 0,
      bitrateBps: 600_000,
      fps: 30,
      resolution: "p360",
    });
    await tick();
    expect(h.encoder().named("setTargets").at(-1)).toMatchObject({
      encoding: 0,
      bitrateBps: 600_000,
      size: { width: 640, height: 360 },
    });
    expect(track.constraints.at(-1)).toMatchObject({
      width: { max: 640 },
      height: { max: 360 },
    });
  });

  it("reports each encoding and the camera frame path to the host", async () => {
    const h = harness({
      caps: cameraCaps(),
      track: "camera",
      publishesCameraLow: true,
      dual: true,
      workerTrackProcessor: true,
    });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const report = h.backendStart.mock.calls[0]?.[2];
    expect(report?.encodings.map((encoding) => encoding.id)).toEqual([0, 1]);
    expect(report?.encodings[0]).toEqual({
      id: 0,
      codecString: "avc1.640028",
      hardwareAsked: true,
      hardwareSupported: true,
    });
    expect(report?.encodings[1]?.hardwareAsked).toBe(false);
    expect(report?.cameraFrames).toBe("worker");
  });

  it("publishes the host's main and low encodings when two sessions run", async () => {    const h = harness({ caps: cameraCaps(), track: "camera", publishesCameraLow: true, dual: true });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const [start] = h.encoder().named("start") as Array<{ encodings: Array<Record<string, unknown>> }>;
    expect(start?.encodings).toHaveLength(2);
    expect(start?.encodings[0]).toMatchObject({
      id: 0,
      size: { width: 1_280, height: 720 },
      fps: 30,
      bitrateBps: 2_500_000,
      keyframeIntervalMs: 3_000,
    });
    expect(start?.encodings[1]).toMatchObject({
      id: 1,
      size: { width: 320, height: 180 },
      fps: 15,
      bitrateBps: 150_000,
      scale: true,
      keyframeIntervalMs: 3_000,
    });
  });

  it("moves the stream and its plans to the shape the encoder took from the frames", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera", publishesCameraLow: true, dual: true });
    const track = new FakeTrack({ width: 360, height: 640 }, { width: 640, height: 360 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const encoder = h.encoder();
    encoder.resize(1, { width: 180, height: 320 });
    encoder.resize(0, { width: 360, height: 640 });
    await tick();
    expect(h.handle.update).toHaveBeenCalledWith(expect.objectContaining({
      stream: expect.objectContaining({ width: 360, height: 640 }),
    }));
    expect(h.controller.getState().encoding).toMatchObject({ width: 360, height: 640 });
  });

  it("publishes main only at 360p30 when the device cannot run two encoders", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera", publishesCameraLow: true, dual: false });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const [start] = h.encoder().named("start") as Array<{ encodings: Array<Record<string, unknown>> }>;
    expect(start?.encodings).toHaveLength(1);
    expect(start?.encodings[0]).toMatchObject({
      id: 0,
      size: { width: 640, height: 360 },
      fps: 30,
    });
  });

  it("keeps one main encoding while the bridge carries no low flag", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera" });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const [start] = h.encoder().named("start") as Array<{ encodings: Array<Record<string, unknown>> }>;
    expect(start?.encodings).toHaveLength(1);
    expect(start?.encodings[0]).toMatchObject({ size: { width: 1_280, height: 720 }, fps: 30 });
  });

  it("reads a camera's frames in the encode worker where it has a track processor", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera", workerTrackProcessor: true });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const [start] = h.encoder().named("start") as Array<Record<string, unknown>>;
    expect(start?.cameraTrack).toBe(track);
    expect(start).not.toHaveProperty("readable");
  });

  it("falls back to the page's frames where the worker has no track processor", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera" });
    const track = new FakeTrack({ width: 1_280, height: 720 });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    expect(await started).toEqual({ ok: true });
    const [start] = h.encoder().named("start") as Array<Record<string, unknown>>;
    expect(start?.readable).toEqual({ track });
    expect(start).not.toHaveProperty("cameraTrack");
  });

  it("publishes beside the screen, in either order, and one failing leaves the other", async () => {
    const screen = harness();
    const camera = harness({ caps: cameraCaps(), track: "camera" });
    await screen.goLive();
    const started = camera.controller.start({ capabilities: camera.caps });
    await tick();
    camera.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 360, height: 640 })));
    expect(await started).toEqual({ ok: true });
    expect(screen.controller.getState().phase).toBe("live");
    expect(camera.controller.getState().phase).toBe("live");

    // A camera failure while the screen is live leaves the screen alone.
    camera.encoder().fail("the camera's encoder failed");
    await tick();
    expect(camera.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "encoder_failed" },
    });
    expect(screen.controller.getState().phase).toBe("live");

    // The other order: the camera first, then the screen, stopping the camera leaves the screen.
    const cameraAgain = harness({ caps: cameraCaps(), track: "camera" });
    const screenAgain = harness();
    const again = cameraAgain.controller.start({ capabilities: cameraAgain.caps });
    await tick();
    cameraAgain.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 360, height: 640 })));
    await again;
    await screenAgain.goLive();
    await cameraAgain.controller.stop();
    expect(cameraAgain.controller.getState().phase).toBe("idle");
    expect(screenAgain.controller.getState().phase).toBe("live");
  });

  it.each(["hang-up", "replacement voice call", "activation change"])(
    "drops a delayed camera after %s", async (change) => {
      const h = harness({ caps: cameraCaps(), track: "camera" });
      let callId: string | null = "video-A", activation = 1;
      const started = h.controller.start({ quality: Q720_15,
        capabilities: h.caps, current: () => callId === "video-A" && activation === 1 });
      await tick();
      if (change === "activation change") activation++;
      else callId = change === "hang-up" ? null : "voice-B";
      if (change === "hang-up") await h.controller.stop();
      const track = new FakeTrack({ width: 360, height: 640 });
      h.pick.answers.at(-1)?.resolve(new FakeStream(track));
      expect(await started).toEqual({ ok: false, reason: "cancelled" });
      expect(track.stopped).toBe(true);
      expect(h.backendStart).not.toHaveBeenCalled();
      expect(h.controller.getState().phase).toBe("idle");
    },
  );

  it("asks for the front camera without arming the screen capture, and says it is a camera", async () => {
    const { h, track, result } = await cameraLive();
    expect(result).toEqual({ ok: true });
    expect(h.order).toEqual(["camera", "start"]);
    expect(h.pick.asked[0]).toEqual({
      video: {
        facingMode: { ideal: "user" },
        width: { ideal: 1_280, max: 1_280 },
        height: { ideal: 720, max: 1_280 },
        frameRate: { ideal: 30, max: 30 },
      },
      audio: false,
    });
    expect(track.contentHint).toBe("motion");
    // A phone held upright: the portrait picture keeps its size under the stood-up cap.
    expect(h.backendStart.mock.calls[0]?.[0]).toEqual({
      quality: { resolution: "p720", frameRate: 30, bestFor: "motion" },
      stream: { codec: "h264_annexb", width: 360, height: 640, fps: 30, audio: false, low: false },
    });
    expect(h.controller.getState()).toMatchObject({ phase: "live", surface: "camera", facing: "user" });
  });

  it("flips to the back camera and back, the stream going on", async () => {
    const { h } = await cameraLive();
    const flipped = h.controller.changeSource();
    await tick();
    expect(h.pick.asked[1]?.video).toMatchObject({ facingMode: { ideal: "environment" } });
    h.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 360, height: 640 })));
    expect(await flipped).toEqual({ ok: true });
    expect(h.controller.getState().facing).toBe("environment");
    expect(h.encoder().named("replaceSource")).toHaveLength(1);
    expect(h.backendStart).toHaveBeenCalledTimes(1);
  });

  it("keeps the share when opening the other camera ends the previous track", async () => {
    const { h, track } = await cameraLive();
    const changing = h.controller.changeSource();
    track.end();
    await tick();
    const replacement = new FakeTrack({ width: 360, height: 640 });
    h.pick.answers.at(-1)?.resolve(new FakeStream(replacement));
    expect(await changing).toEqual({ ok: true });
    expect(h.handle.stop).not.toHaveBeenCalled();
    expect(h.controller.getState()).toMatchObject({ phase: "live", facing: "environment", ended: null });
    expect(track.listenerCount).toBe(0);
    expect(replacement.listenerCount).toBe(1);
    replacement.end();
    await tick();
    expect(h.handle.stop).toHaveBeenCalledTimes(1);
  });

  it("restores the old camera's end listener if a rejected flip leaves it live", async () => {
    const { h, track } = await cameraLive();
    const changing = h.controller.changeSource();
    h.pick.answers.at(-1)?.reject(Object.assign(new Error("no"), { name: "NotAllowedError" }));
    expect(await changing).toEqual({ ok: false, reason: "capture_denied" });
    expect(h.controller.getState()).toMatchObject({ phase: "live", facing: "user", changing: false });
    expect(track.listenerCount).toBe(1);
    track.end();
    await tick();
    expect(h.handle.stop).toHaveBeenCalledTimes(1);
  });

  it("cleans up a rejected flip if the old camera already ended", async () => {
    const { h, track } = await cameraLive();
    const changing = h.controller.changeSource();
    track.end();
    h.pick.answers.at(-1)?.reject(Object.assign(new Error("no"), { name: "NotReadableError" }));
    expect((await changing).ok).toBe(false);
    expect(h.controller.getState()).toMatchObject({ phase: "idle", ended: { reason: "source_closed" } });
    expect(track.listenerCount).toBe(0);
    expect(h.handle.stop).toHaveBeenCalledTimes(1);
    expect(h.encoder().named("stop")).toHaveLength(1);
  });

  it("answers a refused camera as denied, and a device without a camera preset as unsupported", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera" });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.reject(Object.assign(new Error("no"), { name: "NotAllowedError" }));
    expect(await started).toEqual({ ok: false, reason: "capture_denied" });
    expect(h.backendStart).not.toHaveBeenCalled();

    const none = harness({
      caps: { ...capabilities(), cameraPreset: null },
      track: "camera",
    });
    const refused = await none.controller.start({ capabilities: none.caps });
    expect(refused).toEqual({ ok: false, reason: "unsupported" });
  });
});

describe("a video device as the screen track", () => {
  /** A device that reports what it can do, as `getCapabilities` does. */
  class DeviceTrack extends FakeTrack {
    getCapabilities(): MediaTrackCapabilities {
      return {
        width: { min: 640, max: 1_920 },
        height: { min: 360, max: 1_080 },
        frameRate: { min: 1, max: 60 },
      };
    }
  }

  /** A Mac or a desktop that captures no display: only the page encoder's device presets. */
  function deviceCaps(): ScreenShareCapabilities {
    const caps = capabilities();
    return { ...caps, canCapture: false, devicePresets: caps.presets };
  }

  async function deviceLive(quality: ShareQuality = Q1440_60, workerTrackProcessor = true) {
    const h = harness({ caps: deviceCaps(), workerTrackProcessor });
    const track = new DeviceTrack({ width: 1_920, height: 1_080 });
    const started = h.controller.start({
      surface: "device",
      deviceId: "obs-virtual-camera",
      quality,
      capabilities: h.caps,
    });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(track));
    return { h, track, result: await started };
  }

  it("opens the chosen device at the share's quality, within what the device can do", async () => {
    const { h, track, result } = await deviceLive();
    expect(result).toEqual({ ok: true });
    // No system picker: the device opens, then the share starts.
    expect(h.order).toEqual(["camera", "start"]);
    expect(h.pick.asked[0]).toEqual({
      video: {
        deviceId: { exact: "obs-virtual-camera" },
        width: { ideal: 2_560 },
        height: { ideal: 1_440 },
        frameRate: { ideal: 60 },
      },
      audio: false,
    });
    expect(track.constraints[0]).toEqual({
      width: { ideal: 1_920, max: 1_920 },
      height: { ideal: 1_080, max: 1_080 },
      frameRate: { ideal: 60, max: 60 },
    });
    expect(track.contentHint).toBe("motion");
  });

  it("is published through the screen's pipeline at the screen's bitrate table", async () => {
    const { h, track } = await deviceLive({ ...Q1080, bestFor: "text" });
    expect(h.controller.getState()).toMatchObject({
      phase: "live",
      surface: "device",
      bestFor: "text",
      encoding: { width: 1_920, height: 1_080, fps: 30, bitrateBps: 1_500_000 },
    });
    expect(h.backendStart.mock.calls[0]?.[0].stream).toMatchObject({ width: 1_920, height: 1_080 });
    // A getUserMedia track is read the camera's way: in the worker where it can.
    const [start] = h.encoder().named("start") as Array<{ cameraTrack?: unknown }>;
    expect(start?.cameraTrack).toBe(track);
  });

  it("releases the device when the share stops", async () => {
    const { h, track } = await deviceLive();
    await h.controller.stop();
    expect(track.stopped).toBe(true);
    expect(h.handle.stop).toHaveBeenCalledOnce();
    expect(h.controller.getState().phase).toBe("idle");
  });

  it("ends the share when the device goes away", async () => {
    const { h, track } = await deviceLive();
    track.end();
    await tick();
    expect(h.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "source_closed" },
    });
  });

  it("says a refused camera is refused, and starts nothing", async () => {
    const h = harness({ caps: deviceCaps() });
    const started = h.controller.start({
      surface: "device",
      deviceId: "obs-virtual-camera",
      quality: Q1080,
      capabilities: h.caps,
    });
    await tick();
    h.pick.answers.at(-1)?.reject(new DOMException("denied", "NotAllowedError"));
    expect(await started).toEqual({ ok: false, reason: "capture_denied" });
    expect(h.backendStart).not.toHaveBeenCalled();
    expect(h.controller.getState().phase).toBe("idle");
  });

  it("is unsupported where no preset takes a device, and opens nothing", async () => {
    const h = harness({ caps: { ...capabilities(), devicePresets: [] } });
    const result = await h.controller.start({
      surface: "device",
      deviceId: "obs-virtual-camera",
      quality: Q1080,
      capabilities: h.caps,
    });
    expect(result).toEqual({ ok: false, reason: "unsupported" });
    expect(h.pick.asked).toEqual([]);
  });
});

describe("the camera chosen in Settings", () => {
  function cameraCaps(): ScreenShareCapabilities {
    const caps = capabilities();
    const main = { id: 0, width: 1_280, height: 720, fps: 30, targetBps: 2_500_000, floorBps: 1_250_000 };
    const preset = caps.presets.find((each) => each.resolution === "p720" && each.frameRate === 30);
    return {
      ...caps,
      cameraPreset: preset === undefined ? null : { ...preset, encoder: H264 },
      cameraMain: { encoding: main, encoder: H264 },
    };
  }

  it("opens that camera instead of the front one", async () => {
    const h = harness({ caps: cameraCaps(), track: "camera", preferredCamera: "cam-obs" });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 1_280, height: 720 })));
    expect(await started).toEqual({ ok: true });
    const video = h.pick.asked[0]?.video as MediaTrackConstraints;
    expect(video.deviceId).toEqual({ exact: "cam-obs" });
    expect(video.facingMode).toBeUndefined();
  });

  it("opens the default camera and says so when the chosen one is gone", async () => {
    const fallback = vi.fn();
    const h = harness({
      caps: cameraCaps(),
      track: "camera",
      preferredCamera: "unplugged",
      cameraFallback: fallback,
    });
    const started = h.controller.start({ capabilities: h.caps });
    await tick();
    h.pick.answers.at(-1)?.reject(new DOMException("gone", "NotFoundError"));
    await tick();
    h.pick.answers.at(-1)?.resolve(new FakeStream(new FakeTrack({ width: 1_280, height: 720 })));
    expect(await started).toEqual({ ok: true });
    expect(fallback).toHaveBeenCalledOnce();
    const second = h.pick.asked[1]?.video as MediaTrackConstraints;
    expect(second.deviceId).toBeUndefined();
    expect(second.facingMode).toEqual({ ideal: "user" });
  });
});
