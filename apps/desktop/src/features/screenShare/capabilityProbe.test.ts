import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  CameraEncoding,
  ScreenSharePreset,
  ScreenShareSettings,
} from "../../bridge/screenShareBridge";

import {
  browserProbeEnvironment,
  createCapabilityLoader,
  H264_DECODER_LEVELS,
  presetOf,
  probeScreenShareCapabilities,
  type ProbeEnvironment,
} from "./capabilityProbe";

/** The twelve presets the host lists: four sizes at three frame rates. */
function presets(): ScreenSharePreset[] {
  const sizes = [
    ["p720", 1_280, 720, 1_500_000, 900_000],
    ["p1080", 1_920, 1_080, 2_500_000, 1_500_000],
    ["p1440", 2_560, 1_440, 4_000_000, 2_400_000],
    ["source", 2_560, 1_440, 4_000_000, 2_400_000],
  ] as const;
  return sizes.flatMap(([resolution, maxWidth, maxHeight, targetBps, sharpTextBps]) =>
    ([15, 30, 60] as const).map((frameRate) => ({
      resolution,
      frameRate,
      maxWidth,
      maxHeight,
      targetBps,
      sharpTextBps,
      directViewers: 3,
    })),
  );
}

/** The host's camera table: 720p30 main, 320x180 at 15 low. */
const CAMERA_ENCODINGS: CameraEncoding[] = [
  { id: 0, width: 1_280, height: 720, fps: 30, targetBps: 2_500_000, floorBps: 1_250_000 },
  { id: 1, width: 320, height: 180, fps: 15, targetBps: 150_000, floorBps: 75_000 },
];

/** An environment that answers by `supports` and records what it was asked. */
function environment(
  supports: (config: VideoEncoderConfig) => boolean,
  overrides: Partial<ProbeEnvironment> = {},
) {
  const asked: VideoEncoderConfig[] = [];
  const env: ProbeEnvironment = {
    hasCapture: true,
    hasCamera: true,
    encoderSupported: async (config) => {
      asked.push(config);
      return supports(config);
    },
    decoderSupported: async () => true,
    ...overrides,
  };
  return { env, asked };
}

const isH264 = (config: VideoEncoderConfig) => config.codec.startsWith("avc1.");
const isHardware = (config: VideoEncoderConfig) =>
  config.hardwareAcceleration === "prefer-hardware";
const profileOf = (config: VideoEncoderConfig) => config.codec.slice(5, 7);

describe("the encoders", () => {
  it("prefers H.264 in hardware, at the High profile", async () => {
    const { env } = environment((config) => isH264(config) && isHardware(config));
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(capabilities.canCapture).toBe(true);
    const preset = presetOf(capabilities, "p1080", 30);
    expect(preset?.encoder).toEqual({
      codec: "h264_annexb",
      codecString: "avc1.640028",
      hardwareAcceleration: "prefer-hardware",
    });
    // Each preset's largest size decides the level: 1080p60 needs level 4.2, 1440p60 level 5.1.
    expect(presetOf(capabilities, "p1080", 60)?.encoder?.codecString).toBe("avc1.64002a");
    expect(presetOf(capabilities, "p1440", 60)?.encoder?.codecString).toBe("avc1.640033");
    expect(presetOf(capabilities, "source", 15)?.encoder?.codecString).toBe("avc1.640032");
  });

  it("answers for the camera's main at 720p and 360p, and its low encoding in software", async () => {
    const { env, asked } = environment((config) => isH264(config));
    const capabilities = await probeScreenShareCapabilities(
      presets(),
      "none",
      env,
      true,
      CAMERA_ENCODINGS,
    );
    expect(capabilities.cameraPreset).toMatchObject({
      resolution: "p720",
      frameRate: 30,
      targetBps: 1_500_000,
    });
    expect(capabilities.cameraPreset?.encoder).toEqual({
      codec: "h264_annexb",
      codecString: "avc1.64001f",
      hardwareAcceleration: "prefer-hardware",
    });
    expect(capabilities.cameraMain).toEqual({
      encoding: CAMERA_ENCODINGS[0],
      encoder: {
        codec: "h264_annexb",
        codecString: "avc1.64001f",
        hardwareAcceleration: "prefer-hardware",
      },
    });
    expect(capabilities.cameraMainSmall?.encoding).toMatchObject({
      width: 640,
      height: 360,
      fps: 30,
    });
    expect(capabilities.cameraLow?.encoding).toEqual(CAMERA_ENCODINGS[1]);
    expect(capabilities.cameraLow?.encoder).toMatchObject({
      codec: "h264_annexb",
      codecString: "avc1.64001e",
      hardwareAcceleration: "prefer-software",
    });
    // L1T2 stays off (MD-15): no camera config asks for it.
    expect(asked.every((config) => config.scalabilityMode === undefined)).toBe(true);
  });

  it("tries hardware before software, and High, Main and Baseline in turn", async () => {
    const { env, asked } = environment(() => false);
    await probeScreenShareCapabilities([presets()[4] as ScreenSharePreset], "webview", env);
    expect(
      asked.map((config) =>
        config.codec === "vp8" ? "vp8" : `${config.hardwareAcceleration}:${profileOf(config)}`,
      ),
    ).toEqual([
      "prefer-hardware:64",
      "prefer-hardware:4d",
      "prefer-hardware:42",
      "no-preference:64",
      "no-preference:4d",
      "no-preference:42",
      "vp8",
    ]);
  });

  it("probes the preset's largest size and bitrate, in real time, with Annex B", async () => {
    const { env, asked } = environment(() => false);
    await probeScreenShareCapabilities([presets()[4] as ScreenSharePreset], "webview", env);
    expect(asked[0]).toEqual({
      codec: "avc1.640028",
      width: 1_920,
      height: 1_080,
      framerate: 30,
      bitrate: 2_500_000,
      bitrateMode: "variable",
      latencyMode: "realtime",
      hardwareAcceleration: "prefer-hardware",
      avc: { format: "annexb" },
    });
    expect(asked.at(-1)).toMatchObject({ codec: "vp8", width: 1_920, height: 1_080 });
    expect(asked.at(-1)).not.toHaveProperty("avc");
  });

  it("takes the first profile the device encodes", async () => {
    const { env } = environment((config) => isH264(config) && profileOf(config) === "4d");
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(presetOf(capabilities, "p720", 30)?.encoder).toEqual({
      codec: "h264_annexb",
      codecString: "avc1.4d001f",
      hardwareAcceleration: "prefer-hardware",
    });
  });

  it("falls back to software H.264 when no hardware encoder takes it", async () => {
    const { env } = environment((config) => isH264(config) && !isHardware(config));
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(presetOf(capabilities, "p1080", 30)?.encoder?.hardwareAcceleration).toBe(
      "no-preference",
    );
  });

  it("falls back to VP8 where H.264 cannot be encoded, as on a Windows N edition", async () => {
    const { env } = environment((config) => config.codec === "vp8");
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(capabilities.canCapture).toBe(true);
    for (const preset of capabilities.presets) {
      expect(preset.encoder).toEqual({
        codec: "vp8",
        codecString: "vp8",
        hardwareAcceleration: "no-preference",
      });
    }
  });

  it("offers only the presets an encoder takes", async () => {
    // H.264 up to 1080p at 30 fps; VP8 only up to 720p.
    const { env } = environment((config) => {
      if (isH264(config)) return (config.width ?? 0) <= 1_920 && (config.framerate ?? 0) <= 30;
      return (config.width ?? 0) <= 1_280;
    });
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(presetOf(capabilities, "p1080", 30)?.encoder?.codec).toBe("h264_annexb");
    expect(presetOf(capabilities, "p720", 60)?.encoder?.codec).toBe("vp8");
    expect(presetOf(capabilities, "p1080", 60)?.encoder).toBeNull();
    expect(presetOf(capabilities, "p1440", 15)?.encoder).toBeNull();
    expect(capabilities.presets).toHaveLength(12);
    expect(capabilities.canCapture).toBe(true);
  });

  it("cannot capture when no preset has an encoder", async () => {
    const { env } = environment(() => false);
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(capabilities.canCapture).toBe(false);
    expect(capabilities.presets.every((preset) => preset.encoder === null)).toBe(true);
  });

  it("asks no encoder without a capture guard or without the webview APIs", async () => {
    const guardless = environment(() => true);
    const noGuard = await probeScreenShareCapabilities(presets(), "none", guardless.env);
    expect(noGuard.canCapture).toBe(false);
    expect(guardless.asked).toHaveLength(0);

    const bare = environment(() => true, { hasCapture: false });
    const noApis = await probeScreenShareCapabilities(presets(), "webview", bare.env);
    expect(noApis.canCapture).toBe(false);
    expect(bare.asked).toHaveLength(0);
    expect(noApis.presets.every((preset) => preset.encoder === null)).toBe(true);
  });

  it("offers every preset with H.264 in hardware where Rust captures, asking nothing", async () => {
    const { env, asked } = environment(() => false, { hasCapture: false });
    const capabilities = await probeScreenShareCapabilities(presets(), "native", env);
    expect(asked).toHaveLength(0);
    expect(capabilities.canCapture).toBe(true);
    expect(capabilities.native).toBe(true);
    expect(capabilities.presets.every((preset) => preset.encoder?.codec === "h264_annexb")).toBe(
      true,
    );
    // High at each preset's level: 4.0 for 1080p30, 5.1 for 1440p60.
    expect(presetOf(capabilities, "p1080", 30)?.encoder).toEqual({
      codec: "h264_annexb",
      codecString: "avc1.640028",
      hardwareAcceleration: "prefer-hardware",
    });
    expect(presetOf(capabilities, "p1440", 60)?.encoder?.codecString).toBe("avc1.640033");

    const webview = await probeScreenShareCapabilities(presets(), "webview", env);
    expect(webview.native).toBe(false);
  });

  it("keeps the presets the host listed, their costs included", async () => {
    const { env } = environment(() => true);
    const listed = presets();
    const capabilities = await probeScreenShareCapabilities(listed, "webview", env);
    expect(capabilities.presets.map(({ encoder: _encoder, ...rest }) => rest)).toEqual(listed);
  });
});

describe("the decoders", () => {
  it("lists H.264 first, then VP8, and the highest H.264 level the device decodes", async () => {
    const decoded: VideoDecoderConfig[] = [];
    const both = environment(() => false, {
      decoderSupported: async (config) => {
        decoded.push(config);
        return true;
      },
    });
    const bothCapabilities = await probeScreenShareCapabilities(presets(), "webview", both.env);
    expect(bothCapabilities.decoders).toEqual(["h264_annexb", "vp8"]);
    expect(bothCapabilities.h264Level).toBe(51);
    expect(decoded[0]).toEqual({ codec: "avc1.640033", optimizeForLatency: true });
    expect(decoded).toContainEqual({ codec: "vp8", optimizeForLatency: true });

    const level42 = environment(() => false, {
      decoderSupported: async (config) => config.codec !== "avc1.640033",
    });
    const at42 = await probeScreenShareCapabilities(presets(), "webview", level42.env);
    expect(at42.decoders).toEqual(["h264_annexb", "vp8"]);
    expect(at42.h264Level).toBe(42);

    const level40 = environment(() => false, {
      decoderSupported: async (config) => config.codec === "avc1.640028",
    });
    const at40 = await probeScreenShareCapabilities(presets(), "webview", level40.env);
    expect(at40.h264Level).toBe(40);

    const vp8Only = environment(() => false, {
      decoderSupported: async (config) => config.codec === "vp8",
    });
    const vp8 = await probeScreenShareCapabilities(presets(), "webview", vp8Only.env);
    expect(vp8.decoders).toEqual(["vp8"]);
    expect(vp8.h264Level).toBe(0);

    const none = environment(() => false, { decoderSupported: async () => false });
    const neither = await probeScreenShareCapabilities(presets(), "webview", none.env);
    expect(neither.decoders).toEqual([]);
    expect(neither.h264Level).toBe(0);
  });

  it("probes exactly the three decoder levels of design 4.6", () => {
    expect(H264_DECODER_LEVELS).toEqual([
      { level: 40, codecString: "avc1.640028" },
      { level: 42, codecString: "avc1.64002a" },
      { level: 51, codecString: "avc1.640033" },
    ]);
  });

  it("finds them even where the device cannot share", async () => {
    const watcher = environment(() => false, { hasCapture: false });
    const capabilities = await probeScreenShareCapabilities(presets(), "none", watcher.env);
    expect(capabilities.canCapture).toBe(false);
    expect(capabilities.decoders).toEqual(["h264_annexb", "vp8"]);
  });
});

describe("the webview's own answers", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("allows WebKit camera frames without advertising screen capture", () => {
    vi.stubGlobal("VideoEncoder", {});
    vi.stubGlobal("VideoFrame", class {});
    vi.stubGlobal("Worker", class {});
    vi.stubGlobal("HTMLVideoElement", class { requestVideoFrameCallback() {} });
    vi.stubGlobal("MediaStreamTrackProcessor", undefined);
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: vi.fn() } });
    expect(browserProbeEnvironment().hasCamera).toBe(true);
    expect(browserProbeEnvironment().hasCapture).toBe(false);
    vi.stubGlobal("VideoFrame", undefined);
    expect(browserProbeEnvironment().hasCamera).toBe(false);
  });

  it("sees a webview without WebCodecs or capture as unable to do anything", async () => {
    const env = browserProbeEnvironment();
    expect(env.hasCapture).toBe(false);
    await expect(env.encoderSupported({ codec: "vp8", width: 2, height: 2 })).resolves.toBe(false);
    await expect(env.decoderSupported({ codec: "vp8" })).resolves.toBe(false);
  });

  it("asks isConfigSupported, and counts a refusal, a failure or a hang as no", async () => {
    vi.useFakeTimers();
    const isConfigSupported = vi.fn();
    vi.stubGlobal("VideoEncoder", { isConfigSupported });
    vi.stubGlobal("VideoDecoder", { isConfigSupported });
    vi.stubGlobal("Worker", class {});
    vi.stubGlobal("MediaStreamTrackProcessor", class {});
    vi.stubGlobal("navigator", { mediaDevices: { getDisplayMedia: () => undefined } });
    const env = browserProbeEnvironment();
    expect(env.hasCapture).toBe(true);
    const config = { codec: "vp8", width: 2, height: 2 };

    isConfigSupported.mockResolvedValueOnce({ supported: true });
    await expect(env.encoderSupported(config)).resolves.toBe(true);
    isConfigSupported.mockResolvedValueOnce({ supported: false });
    await expect(env.encoderSupported(config)).resolves.toBe(false);
    isConfigSupported.mockResolvedValueOnce({});
    await expect(env.decoderSupported({ codec: "vp8" })).resolves.toBe(false);
    isConfigSupported.mockRejectedValueOnce(new TypeError("bad config"));
    await expect(env.encoderSupported(config)).resolves.toBe(false);

    isConfigSupported.mockReturnValueOnce(new Promise(() => undefined));
    const hanging = env.encoderSupported(config);
    await vi.advanceTimersByTimeAsync(3_000);
    await expect(hanging).resolves.toBe(false);
  });
});

describe("the loader", () => {
  const settings = (guard: boolean): ScreenShareSettings => ({
    helpRelay: true,
    privacyMode: false,
    uploadEstimateBps: 10_000_000,
    capture: guard ? "webview" : "none",
    streamAudio: false,
    streamVolume: { gainPercent: 100, muted: false },
    presets: presets(),
    cameraEncodings: [],
    camera: false,
    ownPicker: false,
    nativeCapture: null,
  });

  it("probes at the first ask and keeps the answer", async () => {
    const { env } = environment(() => true);
    const load = vi.fn(async () => settings(true));
    const loader = createCapabilityLoader({ settings: load, environment: () => env });
    const [first, second] = await Promise.all([loader.load(), loader.load()]);
    expect(first).toBe(second);
    await expect(loader.load()).resolves.toBe(first);
    expect(load).toHaveBeenCalledOnce();
    expect(first.canCapture).toBe(true);
  });

  it("follows the host's word on its capture guard, and asks again while it says no", async () => {
    const { env } = environment(() => true);
    const load = vi
      .fn<() => Promise<ScreenShareSettings>>()
      .mockResolvedValueOnce(settings(false))
      .mockResolvedValue(settings(true));
    const loader = createCapabilityLoader({ settings: load, environment: () => env });
    await expect(loader.load()).resolves.toMatchObject({ canCapture: false });
    await expect(loader.load()).resolves.toMatchObject({ canCapture: true });
    await loader.load();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("tries again after a failure", async () => {
    const { env } = environment(() => true);
    const load = vi
      .fn<() => Promise<ScreenShareSettings>>()
      .mockRejectedValueOnce({ code: "backend_unavailable" })
      .mockResolvedValue(settings(true));
    const loader = createCapabilityLoader({ settings: load, environment: () => env });
    await expect(loader.load()).rejects.toEqual({ code: "backend_unavailable" });
    await expect(loader.load()).resolves.toMatchObject({ canCapture: true });
    expect(load).toHaveBeenCalledTimes(2);
  });
});

describe("a video device", () => {
  it("takes the screen's own encoders in the webview, without asking again", async () => {
    const { env, asked } = environment((config) => isH264(config) && isHardware(config));
    const capabilities = await probeScreenShareCapabilities(presets(), "webview", env, true, [], true);
    const screenAsks = asked.length;
    expect(capabilities.devicePresets).toEqual(capabilities.presets);
    expect(presetOf(capabilities, "p1080", 30, "device")?.encoder?.codec).toBe("h264_annexb");
    // Asked once per preset, for the screen: the device reuses the answers.
    const again = environment((config) => isH264(config) && isHardware(config));
    await probeScreenShareCapabilities(presets(), "webview", again.env, true, [], false);
    expect(again.asked.length).toBe(screenAsks);
  });

  it("probes the page's encoders on a Mac, whose screen is native", async () => {
    const { env } = environment((config) => isH264(config) && !isHardware(config), {
      hasCapture: false,
    });
    const capabilities = await probeScreenShareCapabilities(presets(), "native", env, true, [], true);
    expect(presetOf(capabilities, "p1080", 30)?.encoder?.hardwareAcceleration).toBe(
      "prefer-hardware",
    );
    expect(presetOf(capabilities, "p1080", 30, "device")?.encoder?.hardwareAcceleration).toBe(
      "no-preference",
    );
  });

  it("is not offered on a phone, where the host allows no camera, or without the camera's tools", async () => {
    const { env } = environment(() => true);
    expect((await probeScreenShareCapabilities(presets(), "webview", env, true, [], false))
      .devicePresets).toEqual([]);
    expect((await probeScreenShareCapabilities(presets(), "webview", env, false, [], true))
      .devicePresets).toEqual([]);
    const noCamera = environment(() => true, { hasCamera: false });
    expect((await probeScreenShareCapabilities(presets(), "webview", noCamera.env, true, [], true))
      .devicePresets).toEqual([]);
  });
});
