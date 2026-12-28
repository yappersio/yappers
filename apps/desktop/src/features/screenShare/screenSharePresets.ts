// Sizes, capture hints and codec settings of a screen share (T13, SS4;
// `docs/design/screen-share.md`, "Presets" and "Encoding"). Pure functions: the encode worker, the
// capability probe, the share controller and the decode worker all use them.

import type { ScreenShareCodec } from "../../bridge/screenShareBridge";

export interface Size {
  width: number;
  height: number;
}

/**
 * The size the encoder produces for a source of `source`: the source fitted into `cap`, keeping its
 * aspect and never upscaling, with even sides (a 4:2:0 frame has none odd).
 */
export function fitSize(source: Size, cap: Size): Size {
  const scale = Math.min(1, cap.width / source.width, cap.height / source.height);
  const scaled =
    scale === 1
      ? source
      : { width: Math.round(source.width * scale), height: Math.round(source.height * scale) };
  const even = (side: number, limit: number) =>
    Math.max(2, Math.floor(Math.min(side, limit) / 2) * 2);
  return { width: even(scaled.width, cap.width), height: even(scaled.height, cap.height) };
}

/**
 * The shape a camera encoding takes from a frame's display size: `cap` turned to the frame's
 * orientation, with the frame fitted inside it (even sides, never upscaled, same pixel budget).
 */
export function cameraSizeForFrame(frame: Size, cap: Size): Size {
  const portrait = frame.height > frame.width;
  const capPortrait = cap.height > cap.width;
  const oriented = portrait === capPortrait ? cap : { width: cap.height, height: cap.width };
  return fitSize(frame, oriented);
}

/**
 * The track's `contentHint` from the screen's "Best for": `motion` for Smooth motion, `detail`
 * for Sharp text.
 */
export function contentHintFor(bestFor: "motion" | "text"): "detail" | "motion" {
  return bestFor === "motion" ? "motion" : "detail";
}

// -- H.264 --

/** A level of H.264 (Table A-1 of the standard): its `level_idc` and what it allows. */
interface AvcLevel {
  idc: number;
  /** Macroblocks a second. */
  maxMacroblocksPerSecond: number;
  /** Macroblocks in a frame. */
  maxFrameMacroblocks: number;
}

const AVC_LEVELS: readonly AvcLevel[] = [
  { idc: 30, maxMacroblocksPerSecond: 40_500, maxFrameMacroblocks: 1_620 },
  { idc: 31, maxMacroblocksPerSecond: 108_000, maxFrameMacroblocks: 3_600 },
  { idc: 32, maxMacroblocksPerSecond: 216_000, maxFrameMacroblocks: 5_120 },
  { idc: 40, maxMacroblocksPerSecond: 245_760, maxFrameMacroblocks: 8_192 },
  { idc: 42, maxMacroblocksPerSecond: 522_240, maxFrameMacroblocks: 8_704 },
  { idc: 50, maxMacroblocksPerSecond: 589_824, maxFrameMacroblocks: 22_080 },
  { idc: 51, maxMacroblocksPerSecond: 983_040, maxFrameMacroblocks: 36_864 },
  { idc: 52, maxMacroblocksPerSecond: 2_073_600, maxFrameMacroblocks: 36_864 },
];

/**
 * The `level_idc` of the smallest level that carries `size` at `fps`: 31 for 720p30, 40 for
 * 1080p30, 42 for 1080p60, 50 for 1440p30 and 51 for 1440p60. `null` for a size no level carries.
 */
export function avcLevelIdc(size: Size, fps: number): number | null {
  const frame = Math.ceil(size.width / 16) * Math.ceil(size.height / 16);
  const level = AVC_LEVELS.find(
    (candidate) =>
      frame <= candidate.maxFrameMacroblocks &&
      frame * fps <= candidate.maxMacroblocksPerSecond,
  );
  return level?.idc ?? null;
}

/** The H.264 profiles the probe tries, best first. */
export const AVC_PROFILES = ["high", "main", "constrained_baseline"] as const;

export type AvcProfile = (typeof AVC_PROFILES)[number];

/** `profile_idc` and the constraint flags of each profile: two hex bytes of a codec string. */
const AVC_PROFILE_BYTES: Record<AvcProfile, string> = {
  high: "6400",
  main: "4d00",
  constrained_baseline: "42e0",
};

/** The WebCodecs codec string (`avc1.PPCCLL`) of `profile` at the level `size` and `fps` need. */
export function avcCodecString(profile: AvcProfile, size: Size, fps: number): string | null {
  const idc = avcLevelIdc(size, fps);
  if (idc === null) return null;
  return `avc1.${AVC_PROFILE_BYTES[profile]}${idc.toString(16).padStart(2, "0")}`;
}

// -- Encoder settings --

/** Which encoder a device uses for a preset, as the probe found it. */
export interface EncoderChoice {
  codec: ScreenShareCodec;
  /** The WebCodecs codec string. */
  codecString: string;
  hardwareAcceleration: "prefer-hardware" | "no-preference" | "prefer-software";
}

/**
 * The encoder configuration of a share: real time, variable bitrate, and for H.264 the Annex B
 * format, so that every keyframe carries its parameter sets and a viewer joining needs no separate
 * decoder description.
 */
export function encoderConfig(
  choice: EncoderChoice,
  size: Size,
  fps: number,
  bitrateBps: number,
  bestFor?: "motion" | "text",
): VideoEncoderConfig {
  return {
    codec: choice.codecString,
    width: size.width,
    height: size.height,
    framerate: fps,
    bitrate: bitrateBps,
    bitrateMode: bestFor === "motion" ? "constant" : "variable",
    latencyMode: "realtime",
    hardwareAcceleration: choice.hardwareAcceleration,
    ...(choice.codec === "h264_annexb" ? { avc: { format: "annexb" as const } } : {}),
  };
}

/**
 * The decoder configuration for a stream: H.264 as High at the level its size and frame rate need
 * (a High decoder decodes the other profiles too), VP8 as it is. Tuned for latency.
 */
export function decoderConfig(
  codec: ScreenShareCodec,
  size: Size,
  fps: number,
): VideoDecoderConfig | null {
  const codecString = codec === "vp8" ? "vp8" : avcCodecString("high", size, fps);
  if (codecString === null) return null;
  return { codec: codecString, optimizeForLatency: true };
}
