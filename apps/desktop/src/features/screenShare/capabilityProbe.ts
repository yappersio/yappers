// The capability probe (T13, SS4; `docs/design/screen-share.md`, "Encoding"): what this device can
// share and watch, found once and kept.
//   - A device can capture when the host installed its capture guard (`webviewCapture`, which is
//     `false` on macOS until the native capture slice, and on a WebView2 too old for the guard) and
//     the webview has `getDisplayMedia`, `MediaStreamTrackProcessor`, `VideoEncoder` and workers.
//   - For each preset -- a size preset at a frame rate -- the probe asks
//     `VideoEncoder.isConfigSupported` for the largest size the preset encodes at: H.264 first,
//     hardware before software, and at each the High profile, then Main, then Constrained
//     Baseline, at the level the preset needs; then VP8. A preset no encoder takes is not
//     offered. (Windows N editions lack the H.264 encoder without the Media Feature Pack: the
//     probe finds that and falls back to VP8.)
//   - The codecs this device decodes -- H.264 at 1080p30's level, and VP8 -- are what a watch tells
//     the sharer, which refuses a viewer that decodes the codec it sends.

import {
  getScreenShareSettings,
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

/** A preset, and the encoder this device would use for it. */
export interface PresetCapability extends ScreenSharePreset {
  /** `null` when this device encodes none for the preset: it is not offered. */
  encoder: EncoderChoice | null;
}

export interface ScreenShareCapabilities {
  /** Whether this device can share its screen at all: see the module comment. */
  canCapture: boolean;
  /** Every preset the host lists, in its order. */
  presets: PresetCapability[];
  /** The codecs this device decodes, H.264 first. */
  decoders: ScreenShareCodec[];
}

/** What the probe needs of the webview, so a test can stand in for it. */
export interface ProbeEnvironment {
  /** `getDisplayMedia`, `MediaStreamTrackProcessor`, `VideoEncoder` and workers are all there. */
  hasCapture: boolean;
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
  return {
    hasCapture:
      hasEncoder &&
      typeof Worker !== "undefined" &&
      typeof (globalThis as { MediaStreamTrackProcessor?: unknown }).MediaStreamTrackProcessor !==
        "undefined" &&
      typeof navigator !== "undefined" &&
      typeof navigator.mediaDevices?.getDisplayMedia === "function",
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
 * What this device can share and watch. `webviewCapture` is the host's word on its capture guard
 * (`ScreenShareSettings.webviewCapture`).
 */
export async function probeScreenShareCapabilities(
  presets: readonly ScreenSharePreset[],
  webviewCapture: boolean,
  environment: ProbeEnvironment,
): Promise<ScreenShareCapabilities> {
  const canCapture = webviewCapture && environment.hasCapture;
  const [encoders, decoders] = await Promise.all([
    Promise.all(presets.map((preset) => (canCapture ? chooseEncoder(preset, environment) : null))),
    probeDecoders(environment),
  ]);
  return {
    canCapture: canCapture && encoders.some((encoder) => encoder !== null),
    presets: presets.map((preset, index) => ({ ...preset, encoder: encoders[index] ?? null })),
    decoders,
  };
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
            settings.webviewCapture,
            dependencies.environment(),
          ),
        )
        .then((capabilities) => {
          if (!capabilities.canCapture) probed = null;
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
