// The capability probe (T13, SS4; `docs/design/screen-share.md`, "Encoding"): what this device can
// share and watch, found once and kept.
//   - The host says how the device captures (`ScreenShareSettings.capture`). In the webview
//     (Windows, Linux) a device can capture when the host installed its capture guard (not on a
//     WebView2 too old for it) and the webview has `getDisplayMedia`, `MediaStreamTrackProcessor`,
//     `VideoEncoder` and workers. Natively (macOS 14 and later, SS8) Rust captures and encodes with
//     the hardware H.264 encoder, High at each preset's level: every preset is offered.
//   - For each preset -- a size preset at a frame rate -- the probe asks
//     `VideoEncoder.isConfigSupported` for the largest size the preset encodes at: H.264 first,
//     hardware before software, and at each the High profile, then Main, then Constrained
//     Baseline, at the level the preset needs; then VP8. A preset no encoder takes is not
//     offered. (Windows N editions lack the H.264 encoder without the Media Feature Pack: the
//     probe finds that and falls back to VP8.)
//   - The camera (a DM call's, `cameraMain` / `cameraLow`): where the host allows it and the
//     webview has `getUserMedia`, a frame source (track processor or video callbacks), WebCodecs
//     and workers, the host's main shape is probed at 720p and at 640x360 (a phone outside a
//     one-to-one call), and its low shape at 320x180 with `prefer-software` (MD-10). H.264 only:
//     a software VP8 encoder runs a phone hot. `cameraPreset` stays the "this device can send a
//     camera" answer.
//   - A video device (a camera, or a virtual one such as OBS Virtual Camera) streamed as the
//     screen track: where the host allows a camera on a desktop and the webview has the camera's
//     tools, `devicePresets` are the same presets with the page's own encoder. In the webview
//     they are the screen's answer; on macOS, whose screen is native, the page's encoders are
//     probed for them, since the device is captured and encoded by the page.
//   - The codecs this device decodes -- H.264 at levels 4.0, 4.2 and 5.1, and VP8 -- are what a
//     watch tells the sharer, which refuses a viewer that decodes the codec it sends. The highest
//     H.264 level travels in `h264Level` (40, 42 or 51; 0 without H.264).
//   - `L1T2` stays off (MD-15, M3's decision): no encoder config asks for temporal layers.

import {
  getScreenShareSettings,
  type CameraEncoding,
  type ScreenShareCaptureKind,
  type ScreenShareCodec,
  type ScreenSharePreset,
  type ScreenShareSettings,
} from "../../bridge/screenShareBridge";

import {
  AVC_PROFILES,
  avcCodecString,
  decoderConfig,
  encoderConfig,
  type EncoderChoice,
  type Size,
} from "./screenSharePresets";
import { hasVideoFrameSource } from "./cameraFrames";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/** A preset, and the encoder this device would use for it. */
export interface PresetCapability extends ScreenSharePreset {
  /** `null` when this device encodes none for the preset: it is not offered. */
  encoder: EncoderChoice | null;
}

/** One of the host's camera encodings, and the encoder this device runs it with. */
export interface CameraEncodingPlan {
  /** The host's fixed shape: size, rate, target and floor. */
  encoding: CameraEncoding;
  encoder: EncoderChoice;
}

export interface ScreenShareCapabilities {
  /** Whether this device can share its screen at all: see the module comment. */
  canCapture: boolean;
  /** Rust captures and encodes natively (macOS): the page neither captures nor encodes. */
  native: boolean;
  /** Every preset the host lists, in its order. */
  presets: PresetCapability[];
  /** The codecs this device decodes, H.264 first. */
  decoders: ScreenShareCodec[];
  /** The highest H.264 level this device decodes: 40, 42 or 51; 0 without H.264. */
  h264Level: number;
  /** The preset a DM call's camera is sent at, `null` where this device sends no camera. */
  cameraPreset: PresetCapability | null;
  /** The camera's main encoding (the host's 720p shape), `null` where it cannot run. */
  cameraMain?: CameraEncodingPlan | null;
  /** The same encoding at 640x360, for a phone outside a one-to-one call. */
  cameraMainSmall?: CameraEncodingPlan | null;
  /** The camera's 320x180 low encoding in software, `null` where it cannot run. */
  cameraLow?: CameraEncodingPlan | null;
  /**
   * The presets a video device is streamed at as the screen track, with the page's encoder;
   * empty (or absent) where this device streams no video device.
   */
  devicePresets?: PresetCapability[];
}

/** A camera's low main shape: a phone outside a one-to-one call caps at 360p30. */
export const CAMERA_SMALL_SIZE: Size = { width: 640, height: 360 };

/** What the probe needs of the webview, so a test can stand in for it. */
export interface ProbeEnvironment {
  /** `getDisplayMedia`, `MediaStreamTrackProcessor`, `VideoEncoder` and workers are all there. */
  hasCapture: boolean;
  /** `getUserMedia`, `MediaStreamTrackProcessor`, `VideoEncoder` and workers are all there. */
  hasCamera: boolean;
  encoderSupported(config: VideoEncoderConfig): Promise<boolean>;
  decoderSupported(config: VideoDecoderConfig): Promise<boolean>;
}

/** How long one `isConfigSupported` may take before it counts as "no": a broken driver can hang. */
const PROBE_TIMEOUT_MS = 3_000;

function withTimeout(check: Promise<boolean>): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), PROBE_TIMEOUT_MS);
    check.then(
      (supported) => {
        clearTimeout(timer);
        resolve(supported);
      },
      () => {
        clearTimeout(timer);
        resolve(false);
      },
    );
  });
}

function supportedOf(support: Promise<{ supported?: boolean }>): Promise<boolean> {
  return support.then((result) => result.supported === true);
}

/** The probe's view of the real webview. */
export function browserProbeEnvironment(): ProbeEnvironment {
  const hasEncoder = typeof VideoEncoder !== "undefined";
  const hasDecoder = typeof VideoDecoder !== "undefined";
  const readsFrames =
    hasEncoder &&
    typeof Worker !== "undefined" &&
    typeof (globalThis as { MediaStreamTrackProcessor?: unknown }).MediaStreamTrackProcessor !==
      "undefined" &&
    typeof navigator !== "undefined";
  return {
    hasCapture: readsFrames && typeof navigator.mediaDevices?.getDisplayMedia === "function",
    hasCamera: hasEncoder && typeof Worker !== "undefined" && typeof navigator !== "undefined" &&
      (readsFrames || hasVideoFrameSource()) && typeof navigator.mediaDevices?.getUserMedia === "function",
    encoderSupported: (config) =>
      hasEncoder
        ? withTimeout(supportedOf(VideoEncoder.isConfigSupported(config)))
        : Promise.resolve(false),
    decoderSupported: (config) =>
      hasDecoder
        ? withTimeout(supportedOf(VideoDecoder.isConfigSupported(config)))
        : Promise.resolve(false),
  };
}

/** The first encoder that takes `preset`'s largest size, or `null`. */
async function chooseEncoder(
  preset: ScreenSharePreset,
  environment: ProbeEnvironment,
): Promise<EncoderChoice | null> {
  const size = { width: preset.maxWidth, height: preset.maxHeight };
  const supported = (choice: EncoderChoice) =>
    environment.encoderSupported(encoderConfig(choice, size, preset.frameRate, preset.targetBps));
  for (const hardwareAcceleration of ["prefer-hardware", "no-preference"] as const) {
    for (const profile of AVC_PROFILES) {
      const codecString = avcCodecString(profile, size, preset.frameRate);
      if (codecString === null) continue;
      const choice: EncoderChoice = { codec: "h264_annexb", codecString, hardwareAcceleration };
      if (await supported(choice)) return choice;
    }
  }
  const software: EncoderChoice = {
    codec: "vp8",
    codecString: "vp8",
    hardwareAcceleration: "no-preference",
  };
  return (await supported(software)) ? software : null;
}

/** What the native capture encodes `preset` with: hardware H.264, High at the preset's level. */
function nativeEncoder(preset: ScreenSharePreset): EncoderChoice | null {
  const size = { width: preset.maxWidth, height: preset.maxHeight };
  const codecString = avcCodecString("high", size, preset.frameRate);
  return codecString === null
    ? null
    : { codec: "h264_annexb", codecString, hardwareAcceleration: "prefer-hardware" };
}

/** The H.264 levels the probe answers for: 4.0, 4.2 and 5.1, High profile. */
export const H264_DECODER_LEVELS = [
  { level: 40, codecString: "avc1.640028" },
  { level: 42, codecString: "avc1.64002a" },
  { level: 51, codecString: "avc1.640033" },
] as const;

/** The codecs this device decodes, and the highest H.264 level it takes: 4.0, 4.2 or 5.1. */
async function probeDecoders(
  environment: ProbeEnvironment,
): Promise<{ decoders: ScreenShareCodec[]; h264Level: number }> {
  let h264Level = 0;
  // Highest first: the first that works is the answer.
  for (const candidate of [...H264_DECODER_LEVELS].reverse()) {
    const supported = await environment.decoderSupported({
      codec: candidate.codecString,
      optimizeForLatency: true,
    });
    if (supported) {
      h264Level = candidate.level;
      break;
    }
  }
  const vp8 = await environment.decoderSupported(decoderConfig("vp8", { width: 1, height: 1 }, 30)!);
  const decoders: ScreenShareCodec[] = [];
  if (h264Level > 0) decoders.push("h264_annexb");
  if (vp8) decoders.push("vp8");
  return { decoders, h264Level };
}

/** The H.264 encoder that takes `size` at `fps`, trying `acceleration` in order, or `null`. */
async function chooseCameraEncoder(
  size: Size,
  fps: number,
  targetBps: number,
  environment: ProbeEnvironment,
  acceleration: ReadonlyArray<EncoderChoice["hardwareAcceleration"]>,
): Promise<EncoderChoice | null> {
  for (const hardwareAcceleration of acceleration) {
    for (const profile of AVC_PROFILES) {
      const codecString = avcCodecString(profile, size, fps);
      if (codecString === null) continue;
      const choice: EncoderChoice = { codec: "h264_annexb", codecString, hardwareAcceleration };
      if (await environment.encoderSupported(encoderConfig(choice, size, fps, targetBps))) {
        return choice;
      }
    }
  }
  return null;
}

/**
 * The camera's encodings: the host's main shape at 720p and at 640x360, and its 320x180 low one
 * in software. `cameraPreset` stays the "this device sends a camera" answer.
 */
async function probeCamera(
  presets: readonly ScreenSharePreset[],
  encodings: readonly CameraEncoding[],
  environment: ProbeEnvironment,
): Promise<{
  preset: PresetCapability | null;
  main: CameraEncodingPlan | null;
  mainSmall: CameraEncodingPlan | null;
  low: CameraEncodingPlan | null;
}> {
  const mainEncoding = encodings.find((each) => each.id === 0);
  const lowEncoding = encodings.find((each) => each.id === 1);
  if (mainEncoding === undefined) {
    return { preset: null, main: null, mainSmall: null, low: null };
  }
  const mainSize = { width: mainEncoding.width, height: mainEncoding.height };
  const mainEncoder = await chooseCameraEncoder(
    mainSize,
    mainEncoding.fps,
    mainEncoding.targetBps,
    environment,
    ["prefer-hardware", "no-preference"],
  );
  if (mainEncoder === null) {
    return { preset: null, main: null, mainSmall: null, low: null };
  }
  const smallEncoder = await chooseCameraEncoder(
    CAMERA_SMALL_SIZE,
    mainEncoding.fps,
    mainEncoding.targetBps,
    environment,
    ["prefer-hardware", "no-preference"],
  );
  const lowEncoder =
    lowEncoding === undefined
      ? null
      : await chooseCameraEncoder(
          { width: lowEncoding.width, height: lowEncoding.height },
          lowEncoding.fps,
          lowEncoding.targetBps,
          environment,
          ["prefer-software", "no-preference"],
        );
  const preset = presets.find(
    (each) => each.resolution === "p720" && each.frameRate === mainEncoding.fps,
  );
  return {
    preset: preset === undefined ? null : { ...preset, encoder: mainEncoder },
    main: { encoding: mainEncoding, encoder: mainEncoder },
    mainSmall:
      smallEncoder === null
        ? null
        : { encoding: { ...mainEncoding, width: CAMERA_SMALL_SIZE.width, height: CAMERA_SMALL_SIZE.height }, encoder: smallEncoder },
    low:
      lowEncoding === undefined || lowEncoder === null
        ? null
        : { encoding: lowEncoding, encoder: lowEncoder },
  };
}

/**
 * What this device can share and watch. `capture` is the host's word on how it captures
 * (`ScreenShareSettings.capture`); `cameraEncodings` is the host's fixed camera table;
 * `videoDevices` says a desktop may stream a video device as its screen track.
 */
export async function probeScreenShareCapabilities(
  presets: readonly ScreenSharePreset[],
  capture: ScreenShareCaptureKind,
  environment: ProbeEnvironment,
  camera = false,
  cameraEncodings: readonly CameraEncoding[] = [],
  videoDevices = false,
): Promise<ScreenShareCapabilities> {
  const native = capture === "native";
  const webview = capture === "webview" && environment.hasCapture;
  const [encoders, decoded] = await Promise.all([
    Promise.all(
      presets.map((preset) => {
        if (native) return nativeEncoder(preset);
        return webview ? chooseEncoder(preset, environment) : null;
      }),
    ),
    probeDecoders(environment),
  ]);
  const offered = presets.map((preset, index) => ({ ...preset, encoder: encoders[index] ?? null }));
  const devices = camera && videoDevices && environment.hasCamera;
  const devicePresets = !devices
    ? []
    : webview
      ? offered
      : await Promise.all(
        presets.map(async (preset) => ({
          ...preset,
          encoder: await chooseEncoder(preset, environment),
        })),
      );
  const cameraPlan =
    camera && environment.hasCamera
      ? await probeCamera(presets, cameraEncodings, environment)
      : { preset: null, main: null, mainSmall: null, low: null };
  return {
    canCapture: (native || webview) && encoders.some((encoder) => encoder !== null),
    native,
    presets: offered,
    decoders: decoded.decoders,
    h264Level: decoded.h264Level,
    cameraPreset: cameraPlan.preset,
    cameraMain: cameraPlan.main,
    cameraMainSmall: cameraPlan.mainSmall,
    cameraLow: cameraPlan.low,
    devicePresets,
  };
}

/** What the screen track streams: a screen or window, or a video device. */
export type ShareSource = "screen" | "device";

/** The presets of `source`: the screen's, or a video device's (the page's own encoders). */
export function presetsFor(
  capabilities: ScreenShareCapabilities,
  source: ShareSource,
): PresetCapability[] {
  return source === "device" ? (capabilities.devicePresets ?? []) : capabilities.presets;
}

/** The preset of `resolution` at `frameRate`, if the host lists it for `source`. */
export function presetOf(
  capabilities: ScreenShareCapabilities,
  resolution: ScreenSharePreset["resolution"],
  frameRate: ScreenSharePreset["frameRate"],
  source: ShareSource = "screen",
): PresetCapability | undefined {
  return presetsFor(capabilities, source).find(
    (preset) => preset.resolution === resolution && preset.frameRate === frameRate,
  );
}

export interface CapabilityLoader {
  /**
   * The capabilities, probed on the first call and kept. A failed probe is tried again, and so is
   * an answer that says the device cannot share: the host may not have installed its capture
   * guard yet when it was asked.
   */
  load(): Promise<ScreenShareCapabilities>;
}

export function createCapabilityLoader(dependencies: {
  settings(): Promise<ScreenShareSettings>;
  environment(): ProbeEnvironment;
}): CapabilityLoader {
  let probed: Promise<ScreenShareCapabilities> | null = null;
  return {
    load() {
      probed ??= dependencies
        .settings()
        .then((settings) =>
          probeScreenShareCapabilities(
            settings.presets,
            settings.capture,
            dependencies.environment(),
            settings.camera,
            settings.cameraEncodings,
            !isMobileRuntime(),
          ),
        )
        .then((capabilities) => {
          if (!capabilities.canCapture && capabilities.cameraPreset === null) probed = null;
          return capabilities;
        })
        .catch((error: unknown) => {
          probed = null;
          throw error;
        });
      return probed;
    },
  };
}

/** The app's capabilities: probed once, at the first ask. */
export const screenShareCapabilities = createCapabilityLoader({
  settings: getScreenShareSettings,
  environment: browserProbeEnvironment,
});
