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
//   - The camera (a DM call's, `cameraPreset`): where the host allows it and the webview has
//     `getUserMedia`, a frame source (track processor or video callbacks), WebCodecs and workers, the
//     camera preset (720p at 30 fps) is probed like any other, H.264 only: a software VP8 encoder
//     runs a phone hot.
//   - The codecs this device decodes -- H.264 at 1080p30's level, and VP8 -- are what a watch tells
//     the sharer, which refuses a viewer that decodes the codec it sends.

import {
  getScreenShareSettings,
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
} from "./screenSharePresets";
import { hasVideoFrameSource } from "./cameraFrames";

/** A preset, and the encoder this device would use for it. */
export interface PresetCapability extends ScreenSharePreset {
  /** `null` when this device encodes none for the preset: it is not offered. */
  encoder: EncoderChoice | null;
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
  /** The preset a DM call's camera is sent at, `null` where this device sends no camera. */
  cameraPreset: PresetCapability | null;
}

/**
 * The camera's quality: 720p at most, 30 fps, at the preset's 1.5 Mbit/s (up to its ceiling,
 * down to 40% of it under congestion).
 */
export const CAMERA_QUALITY = { resolution: "p720", frameRate: 30 } as const;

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

/** The codecs this device decodes: H.264 at the level of 1080p30, VP8. */
async function probeDecoders(environment: ProbeEnvironment): Promise<ScreenShareCodec[]> {
  const probed = await Promise.all(
    (["h264_annexb", "vp8"] as const).map(async (codec) => {
      const config = decoderConfig(codec, { width: 1_920, height: 1_080 }, 30);
      return config !== null && (await environment.decoderSupported(config)) ? codec : null;
    }),
  );
  return probed.filter((codec): codec is ScreenShareCodec => codec !== null);
}

/**
 * What this device can share and watch. `capture` is the host's word on how it captures
 * (`ScreenShareSettings.capture`).
 */
export async function probeScreenShareCapabilities(
  presets: readonly ScreenSharePreset[],
  capture: ScreenShareCaptureKind,
  environment: ProbeEnvironment,
  camera = false,
): Promise<ScreenShareCapabilities> {
  const native = capture === "native";
  const webview = capture === "webview" && environment.hasCapture;
  const [encoders, decoders] = await Promise.all([
    Promise.all(
      presets.map((preset) => {
        if (native) return nativeEncoder(preset);
        return webview ? chooseEncoder(preset, environment) : null;
      }),
    ),
    probeDecoders(environment),
  ]);
  const offered = presets.map((preset, index) => ({ ...preset, encoder: encoders[index] ?? null }));
  return {
    canCapture: (native || webview) && encoders.some((encoder) => encoder !== null),
    native,
    presets: offered,
    decoders,
    cameraPreset: camera && environment.hasCamera ? await probeCamera(presets, environment) : null,
  };
}

/**
 * The camera preset with an H.264 encoder for it, or `null`; with two temporal layers where that
 * encoder takes them.
 */
async function probeCamera(
  presets: readonly ScreenSharePreset[],
  environment: ProbeEnvironment,
): Promise<PresetCapability | null> {
  const preset = presets.find(
    (each) =>
      each.resolution === CAMERA_QUALITY.resolution && each.frameRate === CAMERA_QUALITY.frameRate,
  );
  if (preset === undefined) return null;
  const encoder = await chooseEncoder(preset, environment);
  if (encoder?.codec !== "h264_annexb") return null;
  const layered: EncoderChoice = { ...encoder, scalabilityMode: "L1T2" };
  const size = { width: preset.maxWidth, height: preset.maxHeight };
  const takesLayers = await environment.encoderSupported(
    encoderConfig(layered, size, preset.frameRate, preset.targetBps),
  );
  return { ...preset, encoder: takesLayers ? layered : encoder };
}

/** The preset of `resolution` at `frameRate`, if the host lists it. */
export function presetOf(
  capabilities: ScreenShareCapabilities,
  resolution: ScreenSharePreset["resolution"],
  frameRate: ScreenSharePreset["frameRate"],
): PresetCapability | undefined {
  return capabilities.presets.find(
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
