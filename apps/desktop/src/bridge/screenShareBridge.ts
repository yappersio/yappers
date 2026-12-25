import { BridgeValidationError } from "./commandErrors";
// Screen sharing (T13, SS3; `docs/design/screen-share.md`). Mirrors the `screen_share_*` Tauri
// commands of `src-tauri/src/screen_share_commands.rs`, whose state methods and DTOs live in
// `src-tauri/src/state/screen_share.rs` and `screen_share/dto.rs`, the four macOS ones of
// `src-tauri/src/screen_share_native_commands.rs` (SS8), and the `screen-share-changed` event that
// module sends. In short:
//   - Two tracks: a camera and a screen. Each publication names its track, and so does every
//     command. On Windows and Linux the webview captures and encodes (`getDisplayMedia`,
//     WebCodecs); on macOS Rust does both natively for the screen (`ScreenShareSettings.capture`).
//     Rust seals, sends, relays and opens the frames.
//   - `startPublication(track, ...)` opens a channel for the share's events (`onTargets`,
//     `onKeyframeWanted`, ...) and returns a `ShareHandle`; `handle.push` sends one batch of frame
//     messages (`screenShareFrame.ts`) as the raw body of one invoke, or as one base64 string in
//     `frames` on Android, whose webview has no raw body. The answer is one outcome per record.
//   - The page opens ONE frames channel (`screen_share_open_frames`) and `subscribe`s each
//     `(sharer, track)` on it. Rust sends each subscription's events at once as
//     `{ subscription, event }`, and its frames in batches shared by every subscription; the bridge
//     splits each batch, calls the right subscription's `onFrame` in order, and acknowledges the
//     batch once. A decoder that cannot keep up asks `requestKeyframe`; `reportDecoder` is
//     collected into the next acknowledgement.
//   - Opening the frames channel again (a page reload) ends the old one and every subscription on
//     it, on the host side.
//   - A handle's handlers are called only after the promise that returned the handle resolved,
//     from a microtask after the awaiting code ran, and never after the share or watch ended. A
//     malformed event or frame is dropped, never handed on.
//   - The webview may capture only while a click armed it: `armScreenCapture` right before
//     `getDisplayMedia`, `disarmScreenCapture` once that call settled.
//   - A native share (`startNativeScreenShare`) is always the screen track, opens the system's
//     picker in Rust and needs no frames from the page; its handle changes the source and the
//     quality. A capture refused for the Screen Recording permission is
//     `screen_share_capture_denied`, and `openScreenRecordingSettings` opens the place to allow it.
//   - A share's sound (SS7) is Rust's own: `stream.audio` in the share's settings turns the capture
//     of what the system plays, less Hub's own sound, on and off, where the platform can
//     (`ScreenShareSettings.streamAudio`, Windows and macOS 14.2+). A viewer hears it in its voice
//     mix at the stream volume (`setScreenShareStreamVolume`), which no person's volume touches.
//   - Locking the app, leaving the call, a Listen standing and the like end a share or a watch
//     from the Rust side, with the reason in the `ended` event.

import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { commandErrorCode } from "./backend";
import { encodeBase64 } from "./base64";
import {
  encodeFrameBatch,
  MEDIA_TRACKS,
  readFrameBatch,
  readFrameBatchNumber,
  readFrameMessage,
  SCREEN_SHARE_CODECS,
  type MediaTrack,
  type ScreenShareCodec,
} from "./screenShareFrame";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export { MEDIA_TRACKS, SCREEN_SHARE_CODECS, type MediaTrack, type ScreenShareCodec } from "./screenShareFrame";

export const SCREEN_SHARE_CHANGED_EVENT = "screen-share-changed";

/** The size presets, smallest first; "source" is the display's own size, up to 1440p. */
export const SHARE_RESOLUTIONS = ["p360", "p720", "p1080", "p1440", "source"] as const;
export type ShareResolution = (typeof SHARE_RESOLUTIONS)[number];

export const SHARE_FRAME_RATES = [15, 30, 60] as const;
export type ShareFrameRate = (typeof SHARE_FRAME_RATES)[number];

/** The screen's bitrate column: Smooth motion (games, video) or Sharp text (documents, code). */
export const SHARE_BEST_FOR = ["motion", "text"] as const;
export type ShareBestFor = (typeof SHARE_BEST_FOR)[number];

/** What the sharer is told when the share lowers its quality. */
export const SHARE_NOTICES = ["capture_limited", "viewer_skips", "path_pressure", "relay_pressure", "relay_budget"] as const;
export type ShareNotice = (typeof SHARE_NOTICES)[number];

/** Why a share ended. */
export const SHARE_END_REASONS = ["stopped", "listen_standing", "call_left", "app_locked"] as const;
export type ShareEndReason = (typeof SHARE_END_REASONS)[number];

/** Why a native capture stopped on its own: the system's "Stop", a closed window, a failure. */
export const CAPTURE_END_REASONS = ["stopped", "source_closed", "failed"] as const;

/** How a native capture took its pictures: a whole screen, a window cut from its screen, or the window's own capture. */
export const NATIVE_WAYS = ["monitor", "crop", "window"] as const;
export type NativeWay = (typeof NATIVE_WAYS)[number];
const NATIVE_ENCODERS = ["hardware", "software"] as const;

/** A native capture's numbers over its last stats window (Windows). */
export interface NativeShareStats {
  windowMs: number;
  /** New pictures the source delivered. */
  captured: number;
  /** Pictures encoded, repeats included. */
  encoded: number;
  /** Of those, the last picture again, to keep the pace. */
  repeated: number;
  /** Frames the share took. */
  sent: number;
  way: NativeWay;
  encoder: (typeof NATIVE_ENCODERS)[number];
}
export type CaptureEndReason = (typeof CAPTURE_END_REASONS)[number];

/** How this device captures the screen: in the webview, natively in Rust (macOS), or not at all. */
export const SCREEN_SHARE_CAPTURE_KINDS = ["webview", "native", "none"] as const;
export type ScreenShareCaptureKind = (typeof SCREEN_SHARE_CAPTURE_KINDS)[number];
/**
 * Who chooses what a share shows. `list`: the app's own picker lists the screens and windows
 * (Windows' native capture). `kind`: the app asks Screen or Window, then the system's picker lists
 * that kind (macOS' native capture). `system`: the system's picker asks for everything.
 */
export const SCREEN_SHARE_PICKERS = ["list", "kind", "system"] as const;
export type ScreenSharePicker = (typeof SCREEN_SHARE_PICKERS)[number];

export const VIEWER_NOTICES = ["reconnecting", "catching_up"] as const;
export type ViewerNotice = (typeof VIEWER_NOTICES)[number];

/** Why a watch ended. */
export const WATCH_END_REASONS = [
  "stream_ended",
  "full",
  "not_live",
  "unsupported_codec",
  "unavailable",
  "link_lost",
  "blocked",
  "stopped",
  "call_left",
  "app_locked",
] as const;
export type WatchEndReason = (typeof WATCH_END_REASONS)[number];

export const PUSH_OUTCOMES = ["accepted", "dropped", "stale"] as const;

/**
 * What became of one pushed frame. `dropped`: the frame was turned back -- the share could not take
 * it now, or the chain it belongs to is broken -- so the encoder's next frame of that encoding
 * should be a keyframe. `stale`: no share of this number is live any more; stop encoding.
 */
export type PushOutcome = (typeof PUSH_OUTCOMES)[number];

/** A participant device of the call. */
export interface StreamPeer {
  accountId: string;
  deviceId: string;
}

/** One encoding of a stream. */
export interface StreamEncoding {
  /** `0` main, `1` a camera's low encoding. */
  id: number;
  codec: ScreenShareCodec;
  width: number;
  height: number;
  fps: number;
  bitrateKbps: number;
  temporalLayers: number;
}

/** The encoding a stream's own description leads with: id 0, or the first one. */
export function mainEncoding(info: StreamInfo): StreamEncoding {
  return info.encodings.find((encoding) => encoding.id === 0) ?? info.encodings[0];
}

/** The stream a peer announced. */
export interface StreamInfo {
  /** The share's number: a random 64-bit value, as decimal text. */
  generation: string;
  /** The stream carries sound (a screen only). */
  sound: boolean;
  encodings: StreamEncoding[];
}

export interface ShareQuality {
  resolution: ShareResolution;
  frameRate: ShareFrameRate;
  /** The bitrate column: Smooth motion or Sharp text. */
  bestFor: ShareBestFor;
}

/** What the encoder produces. */
export interface StreamSettings {
  codec: ScreenShareCodec;
  width: number;
  height: number;
  fps: number;
  audio: boolean;
  /** A camera publishes its low encoding beside the main one (`0` and `1`). */
  low: boolean;
}

/** What a subscription asks for: the encoding (`null` keeps the place, no video), and limits. */
export interface WatchWant {
  /** `0` main, `1` a camera's low encoding, `null` paused. */
  encoding: 0 | 1 | null;
  /** The most temporal layers this device decodes. */
  maxTemporal: number;
  /** The tile's pixel height, a hint for the publisher. */
  maxHeight: number;
}

/** Main encoding, no temporal or size limit. */
export const DEFAULT_WATCH_WANT: WatchWant = { encoding: 0, maxTemporal: 0, maxHeight: 0 };

/** Where a camera's frames are read (MD-13): the encode worker, the page, or video callbacks. */
export type CameraFramePath = "worker" | "page" | "video";

/** One encoding the page runs, for the log (test 0.0.1 #47). */
export interface EncoderEncodingReport {
  /** `0` main, `1` a camera's low encoding. */
  id: number;
  /** Its WebCodecs codec string. */
  codecString: string;
  /** Whether the encoder was asked to run in hardware. */
  hardwareAsked: boolean;
  /** Whether the hardware-accelerated configuration was supported. */
  hardwareSupported: boolean;
}

/**
 * The encoders a share runs on, for the log (test 0.0.1 #47): each encoding's WebCodecs codec
 * string and hardware answer, and where the camera's frames are read.
 */
export interface EncoderReport {
  encodings: EncoderEncodingReport[];
  cameraFrames: CameraFramePath;
}

/** What going live, or changing a live share, asks for. */
export interface ShareSettings {
  quality: ShareQuality;
  stream: StreamSettings;
}

/** One quality the Go Live modal offers, with what it costs. */
export interface ScreenSharePreset {
  resolution: ShareResolution;
  frameRate: ShareFrameRate;
  /** The largest size the preset encodes at, keeping the aspect and never upscaling. */
  maxWidth: number;
  maxHeight: number;
  /** The bitrate the preset aims for in the Smooth motion column, in bits a second. */
  targetBps: number;
  /** The bitrate the preset aims for in the Sharp text column. */
  sharpTextBps: number;
  /** How many viewers this device's upload feeds directly at it. */
  directViewers: number;
}

/** One fixed camera encoding, from the host's own table. */
export interface CameraEncoding {
  id: number;
  width: number;
  height: number;
  fps: number;
  targetBps: number;
  floorBps: number;
}

/** The loudest the stream volume goes, in percent of the sound as sent. */
export const MAX_STREAM_GAIN_PERCENT = 200;

/** How loud the sound of a watched stream plays, apart from every voice. */
export interface StreamVolume {
  /** `0..=200`, 100 as the sharer sends it. */
  gainPercent: number;
  muted: boolean;
}

export interface ScreenShareSettings {
  /** "Help relay calls and streams" (Settings > Voice): this device passes calls and streams on. On by default. */
  helpRelay: boolean;
  /** Privacy mode sends everything through relays: fewer viewers are fed directly. */
  privacyMode: boolean;
  /** What this device's upload is taken to carry, in bits a second. */
  uploadEstimateBps: number;
  /** How this device captures the screen; `none` hides sharing. */
  capture: ScreenShareCaptureKind;
  /**
   * Whether this platform captures the system's sound without Hub's own; `false` hides "Include
   * sound". `false` until the host has found out, which it starts doing at the first ask.
   */
  streamAudio: boolean;
  /** How loud every stream this device watches plays, kept per device. */
  streamVolume: StreamVolume;
  /** Every size preset at every frame rate: sizes ascending, each at 15, 30 and 60. */
  presets: ScreenSharePreset[];
  /** The camera's two encodings, main first: the shape the page encodes at. */
  cameraEncodings: CameraEncoding[];
  /** The webview may send its camera in a DM call (Windows, Android); `false` hides "Camera". */
  camera: boolean;
  /** Who chooses the source: the Go Live modal's cards follow it. */
  picker: ScreenSharePicker;
  /**
   * Settings > Voice's switch of the built-in capture (Windows): whether it is on; `null` where
   * there is none to switch. Off, a share captures in the page.
   */
  nativeCapture: boolean | null;
}

/** One viewer of this device's share, and where the relay tree placed it. */
export interface LiveViewer {
  peer: StreamPeer;
  /** The relaying viewer that feeds it, `null` for this device itself. */
  parent: StreamPeer | null;
  /** Hops from this device. */
  depth: number;
}

/** One publication of this device, as its sharer sees it. */
export interface LiveShare {
  track: MediaTrack;
  generation: string;
  quality: ShareQuality;
  stream: StreamSettings;
  viewers: LiveViewer[];
}

/** One publication this device watches. */
export interface WatchedStream {
  sharer: StreamPeer;
  track: MediaTrack;
}

/** A peer of the call that announced it is live. */
export interface AnnouncedStream {
  sharer: StreamPeer;
  track: MediaTrack;
  info: StreamInfo;
}

/** Screen sharing in this device's call now. */
export interface ScreenShareState {
  /** Every publication of this device, by track. */
  live: LiveShare[];
  /** Every publication this device watches. */
  watching: WatchedStream[];
  /** The call's peers that announced they are live. */
  streams: AnnouncedStream[];
}

/** What the encoder aims for now, for one encoding. */
export interface EncoderTargets {
  encoding: number;
  bitrateBps: number;
  fps: number;
  resolution: ShareResolution;
}

/** One subscription's path, counts and measured bitrate: the stats of M6. */
export interface SubscriptionStatus {
  sharer: StreamPeer;
  track: MediaTrack;
  generation: string | null;
  parent: StreamPeer | null;
  depth: number | null;
  path: "direct" | "relay" | "unknown" | null;
  parentRttMs: number | null;
  measuredBps: number | null;
  /** The sharer sent a frame newer than the last one this page was handed. A still screen sends
   * none, so this tells a stuck picture from a still one. */
  behind: boolean;
  totals: {
    receivedFrames: number;
    receivedBytes: number;
    skippedFrames: number;
    lateFrames: number;
    reparents: number;
    relayedFrames: number;
    relayDropped: number;
    relaySkips: number;
  };
}

/** The 10 s lifecycle line of one track or subscription: numbers and closed words only. */
export interface MediaStats {
  track: MediaTrack;
  encoding: number | null;
  captureFps: number;
  encodeFps: number;
  encodeMs: number;
  bitrateBps: number;
  keyframes: number;
  droppedFrames: number;
  /** The capture's delivered size, when it reports one. */
  deliveredWidth: number | null;
  deliveredHeight: number | null;
  /** The size the encoding aims at. */
  askedWidth: number;
  askedHeight: number;
  /** Frames turned back by the encoder's queue, the page's pipeline and the host. */
  droppedEncoderQueue: number;
  droppedPipeline: number;
  droppedHost: number;
  /** The measured bitrate over the encoding's pixels a second. */
  bitsPerPixel: number;
  receivedFps: number;
  decodedFps: number;
  delayMs: number;
  frozenMs: number;
  frozenCount: number;
  path: "direct" | "relay" | "unknown" | null;
  /** What a watch did about a picture that stood still; a publisher has none of these. */
  keyframesAsked?: number;
  keyframesAnswered?: number;
  /** The longest wait for a keyframe that was asked for. */
  keyframeWaitMs?: number;
  decoderErrors?: number;
  /** Frames the decode side turned back. */
  droppedDecode?: number;
  /** Batches or records of the frames channel this page could not read. */
  droppedBatches?: number;
  /** Watches made again because the picture stood still. */
  rewatches?: number;
}

// -- Validation --

const GENERATION_PATTERN = /^[0-9]{1,20}$/u;
const U64_MAX = (1n << 64n) - 1n;
const MAX_DIMENSION = 4_096;
const MAX_FPS = 60;

function assertGeneration(value: unknown, field: string): asserts value is string {
  if (
    typeof value !== "string" ||
    !GENERATION_PATTERN.test(value) ||
    BigInt(value) > U64_MAX ||
    BigInt(value) === 0n
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertRange(
  value: unknown,
  min: number,
  max: number,
  field: string,
): asserts value is number {
  assertSafeCount(value, field, max);
  if (value < min) throw new BridgeValidationError(`${field} is invalid`);
}

function parsePeer(value: unknown, context: string): StreamPeer {
  const peer = record(value, context);
  exactKeys(peer, ["accountId", "deviceId"], context);
  assertScopedId(peer.accountId, `${context} accountId`);
  assertScopedId(peer.deviceId, `${context} deviceId`);
  return { accountId: peer.accountId, deviceId: peer.deviceId };
}

function parseEncoding(value: unknown, context: string): StreamEncoding {
  const encoding = record(value, context);
  exactKeys(
    encoding,
    ["id", "codec", "width", "height", "fps", "bitrateKbps", "temporalLayers"],
    context,
  );
  assertSafeCount(encoding.id, `${context} id`, 2);
  assertClosedValue(encoding.codec, SCREEN_SHARE_CODECS, `${context} codec`);
  assertRange(encoding.width, 1, MAX_DIMENSION, `${context} width`);
  assertRange(encoding.height, 1, MAX_DIMENSION, `${context} height`);
  assertRange(encoding.fps, 1, MAX_FPS, `${context} fps`);
  assertSafeCount(encoding.bitrateKbps, `${context} bitrateKbps`, 65_535);
  assertSafeCount(encoding.temporalLayers, `${context} temporalLayers`, 3);
  return {
    id: encoding.id,
    codec: encoding.codec,
    width: encoding.width,
    height: encoding.height,
    fps: encoding.fps,
    bitrateKbps: encoding.bitrateKbps,
    temporalLayers: encoding.temporalLayers,
  };
}

function parseStreamInfo(value: unknown, context: string): StreamInfo {
  const info = record(value, context);
  exactKeys(info, ["generation", "sound", "encodings"], context);
  assertGeneration(info.generation, `${context} generation`);
  assertBoolean(info.sound, `${context} sound`);
  const encodings = array(info.encodings, `${context} encodings`).map((encoding) =>
    parseEncoding(encoding, `${context} encoding`),
  );
  if (encodings.length === 0) throw new BridgeValidationError(`${context} names no encoding`);
  return { generation: info.generation, sound: info.sound, encodings };
}

function parseFrameRate(value: unknown, context: string): ShareFrameRate {
  if (!(SHARE_FRAME_RATES as readonly unknown[]).includes(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value as ShareFrameRate;
}

function parseQuality(value: unknown, context: string): ShareQuality {
  const quality = record(value, context);
  exactKeys(quality, ["resolution", "frameRate", "bestFor"], context);
  assertClosedValue(quality.resolution, SHARE_RESOLUTIONS, `${context} resolution`);
  assertClosedValue(quality.bestFor, SHARE_BEST_FOR, `${context} bestFor`);
  return {
    resolution: quality.resolution,
    frameRate: parseFrameRate(quality.frameRate, `${context} frameRate`),
    bestFor: quality.bestFor,
  };
}

function parseStreamSettings(value: unknown, context: string): StreamSettings {
  const stream = record(value, context);
  exactKeys(stream, ["codec", "width", "height", "fps", "audio", "low"], context);
  assertClosedValue(stream.codec, SCREEN_SHARE_CODECS, `${context} codec`);
  assertRange(stream.width, 1, MAX_DIMENSION, `${context} width`);
  assertRange(stream.height, 1, MAX_DIMENSION, `${context} height`);
  assertRange(stream.fps, 1, MAX_FPS, `${context} fps`);
  assertBoolean(stream.audio, `${context} audio`);
  assertBoolean(stream.low, `${context} low`);
  return {
    codec: stream.codec,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    audio: stream.audio,
    low: stream.low,
  };
}

/** `settings` as the backend takes them: checked, with exactly the keys it reads. */
export function shareSettingsArgument(settings: ShareSettings): ShareSettings {
  return {
    quality: parseQuality({ ...settings.quality }, "Share quality"),
    stream: parseStreamSettings({ ...settings.stream }, "Share stream settings"),
  };
}

function parsePreset(value: unknown): ScreenSharePreset {
  const preset = record(value, "Screen share preset");
  exactKeys(
    preset,
    ["resolution", "frameRate", "maxWidth", "maxHeight", "targetBps", "sharpTextBps", "directViewers"],
    "Screen share preset",
  );
  assertClosedValue(preset.resolution, SHARE_RESOLUTIONS, "Screen share preset resolution");
  assertRange(preset.maxWidth, 1, MAX_DIMENSION, "Screen share preset maxWidth");
  assertRange(preset.maxHeight, 1, MAX_DIMENSION, "Screen share preset maxHeight");
  assertSafeCount(preset.targetBps, "Screen share preset targetBps");
  assertSafeCount(preset.sharpTextBps, "Screen share preset sharpTextBps");
  assertSafeCount(preset.directViewers, "Screen share preset directViewers", 255);
  return {
    resolution: preset.resolution,
    frameRate: parseFrameRate(preset.frameRate, "Screen share preset frameRate"),
    maxWidth: preset.maxWidth,
    maxHeight: preset.maxHeight,
    targetBps: preset.targetBps,
    sharpTextBps: preset.sharpTextBps,
    directViewers: preset.directViewers,
  };
}

function parseCameraEncoding(value: unknown): CameraEncoding {
  const encoding = record(value, "Camera encoding");
  exactKeys(encoding, ["id", "width", "height", "fps", "targetBps", "floorBps"], "Camera encoding");
  assertSafeCount(encoding.id, "Camera encoding id", 2);
  assertRange(encoding.width, 1, MAX_DIMENSION, "Camera encoding width");
  assertRange(encoding.height, 1, MAX_DIMENSION, "Camera encoding height");
  assertRange(encoding.fps, 1, MAX_FPS, "Camera encoding fps");
  assertSafeCount(encoding.targetBps, "Camera encoding targetBps");
  assertSafeCount(encoding.floorBps, "Camera encoding floorBps");
  return {
    id: encoding.id,
    width: encoding.width,
    height: encoding.height,
    fps: encoding.fps,
    targetBps: encoding.targetBps,
    floorBps: encoding.floorBps,
  };
}

function parseStreamVolume(value: unknown): StreamVolume {
  const volume = record(value, "Stream volume");
  exactKeys(volume, ["gainPercent", "muted"], "Stream volume");
  assertSafeCount(volume.gainPercent, "Stream volume gainPercent", MAX_STREAM_GAIN_PERCENT);
  assertBoolean(volume.muted, "Stream volume muted");
  return { gainPercent: volume.gainPercent, muted: volume.muted };
}

function parseSettings(value: unknown): ScreenShareSettings {
  const settings = record(value, "Screen share settings");
  exactKeys(
    settings,
    [
      "helpRelay",
      "privacyMode",
      "uploadEstimateBps",
      "capture",
      "streamAudio",
      "streamVolume",
      "presets",
      "cameraEncodings",
      "camera",
      "picker",
      "nativeCapture",
    ],
    "Screen share settings",
  );
  assertBoolean(settings.helpRelay, "Screen share settings helpRelay");
  assertBoolean(settings.privacyMode, "Screen share settings privacyMode");
  assertSafeCount(settings.uploadEstimateBps, "Screen share settings uploadEstimateBps");
  assertClosedValue(settings.capture, SCREEN_SHARE_CAPTURE_KINDS, "Screen share settings capture");
  assertBoolean(settings.streamAudio, "Screen share settings streamAudio");
  assertBoolean(settings.camera, "Screen share settings camera");
  assertClosedValue(settings.picker, SCREEN_SHARE_PICKERS, "Screen share settings picker");
  if (settings.nativeCapture !== null) {
    assertBoolean(settings.nativeCapture, "Screen share settings nativeCapture");
  }
  return {
    helpRelay: settings.helpRelay,
    privacyMode: settings.privacyMode,
    uploadEstimateBps: settings.uploadEstimateBps,
    capture: settings.capture,
    streamAudio: settings.streamAudio,
    streamVolume: parseStreamVolume(settings.streamVolume),
    presets: array(settings.presets, "Screen share settings presets").map(parsePreset),
    cameraEncodings: array(settings.cameraEncodings, "Screen share settings cameraEncodings").map(
      parseCameraEncoding,
    ),
    camera: settings.camera,
    picker: settings.picker,
    nativeCapture: settings.nativeCapture,
  };
}

function parseLiveViewer(value: unknown): LiveViewer {
  const viewer = record(value, "Screen share viewer");
  exactKeys(viewer, ["peer", "parent", "depth"], "Screen share viewer");
  assertRange(viewer.depth, 1, 255, "Screen share viewer depth");
  return {
    peer: parsePeer(viewer.peer, "Screen share viewer peer"),
    parent: viewer.parent === null ? null : parsePeer(viewer.parent, "Screen share viewer parent"),
    depth: viewer.depth,
  };
}

function parseLiveShare(value: unknown): LiveShare {
  const live = record(value, "Live share");
  exactKeys(live, ["track", "generation", "quality", "stream", "viewers"], "Live share");
  assertGeneration(live.generation, "Live share generation");
  return {
    track: parseTrack(live.track, "Live share track"),
    generation: live.generation,
    quality: parseQuality(live.quality, "Live share quality"),
    stream: parseStreamSettings(live.stream, "Live share stream"),
    viewers: array(live.viewers, "Live share viewers").map(parseLiveViewer),
  };
}

function parseTrack(value: unknown, context: string): MediaTrack {
  assertClosedValue(value, MEDIA_TRACKS, context);
  return value as MediaTrack;
}

function parseWatchedStream(value: unknown): WatchedStream {
  const watched = record(value, "Watched stream");
  exactKeys(watched, ["sharer", "track"], "Watched stream");
  return {
    sharer: parsePeer(watched.sharer, "Watched stream sharer"),
    track: parseTrack(watched.track, "Watched stream track"),
  };
}

function parseAnnouncedStream(value: unknown): AnnouncedStream {
  const stream = record(value, "Announced stream");
  exactKeys(stream, ["sharer", "track", "info"], "Announced stream");
  return {
    sharer: parsePeer(stream.sharer, "Announced stream sharer"),
    track: parseTrack(stream.track, "Announced stream track"),
    info: parseStreamInfo(stream.info, "Announced stream info"),
  };
}

export function parseScreenShareState(value: unknown): ScreenShareState {
  const state = record(value, "Screen share state");
  exactKeys(state, ["live", "watching", "streams"], "Screen share state");
  return {
    live: array(state.live, "Screen share live").map(parseLiveShare),
    watching: array(state.watching, "Screen share watching").map(parseWatchedStream),
    streams: array(state.streams, "Screen share streams").map(parseAnnouncedStream),
  };
}

// -- Drawing on a shared screen --

/** What became of this device's request to draw on the screen it watches. */
export type DrawStatus = "granted" | "declined" | "revoked" | "expired";
const DRAW_STATUSES = ["granted", "declined", "revoked", "expired"] as const;
/** The palette a sharer gives drawers their colour from (`DRAW_PALETTE` in `drawModel.ts`). */
const DRAW_COLORS = 8;
/** The most points one stroke batch carries, as x then y numbers. */
export const DRAW_BATCH_MAX_POINTS = 64;
/** The widest line, in thousandths of the frame's height. */
export const DRAW_MAX_WIDTH = 32;

/** One stroke batch to show. `points` is flat, x then y, each `0..=65535` across the frame. */
export interface DrawnStroke {
  drawer: StreamPeer;
  color: number;
  stroke: number;
  width: number;
  end: boolean;
  points: number[];
}

/** One allowed drawer and its palette colour. */
export interface Drawer {
  peer: StreamPeer;
  color: number;
}

/** One batch of a stroke this device draws. */
export interface StrokeBatch {
  stroke: number;
  width: number;
  end: boolean;
  points: number[];
}

function parseDrawPoints(value: unknown, context: string): number[] {
  const points = array(value, context);
  if (points.length === 0 || points.length % 2 !== 0 || points.length > 2 * DRAW_BATCH_MAX_POINTS) {
    throw new BridgeValidationError(`${context} has a bad length`);
  }
  for (const point of points) assertSafeCount(point, context, 65_535);
  return points as number[];
}

function parseDrawnStroke(value: unknown, context: string): DrawnStroke {
  const stroke = record(value, context);
  exactKeys(stroke, ["drawer", "color", "stroke", "width", "end", "points"], context);
  assertSafeCount(stroke.color, `${context} color`, DRAW_COLORS - 1);
  assertSafeCount(stroke.stroke, `${context} stroke`, 4_294_967_295);
  assertRange(stroke.width, 1, DRAW_MAX_WIDTH, `${context} width`);
  if (typeof stroke.end !== "boolean") throw new BridgeValidationError(`${context} end`);
  return {
    drawer: parsePeer(stroke.drawer, `${context} drawer`),
    color: stroke.color,
    stroke: stroke.stroke,
    width: stroke.width,
    end: stroke.end,
    points: parseDrawPoints(stroke.points, `${context} points`),
  };
}

function parseDrawer(value: unknown): Drawer {
  const drawer = record(value, "Drawer");
  exactKeys(drawer, ["peer", "color"], "Drawer");
  assertSafeCount(drawer.color, "Drawer color", DRAW_COLORS - 1);
  return { peer: parsePeer(drawer.peer, "Drawer peer"), color: drawer.color };
}

/**
 * The sharer allows or declines `viewer`'s request to draw on this device's screen. A request that
 * is gone already (it expired, or the viewer left) is no error.
 */
export async function answerDrawRequest(viewer: StreamPeer, allow: boolean): Promise<void> {
  await invoke<unknown>("screen_share_answer_draw", {
    viewer: parsePeer({ ...viewer }, "viewer"),
    allow,
  }).catch(ignoreRefusals(["screen_share_no_draw_request", "screen_share_not_live", "screen_share_not_in_call"]));
}

/** The sharer takes drawing back from `viewer`; one that draws no more is no error. */
export async function revokeDraw(viewer: StreamPeer): Promise<void> {
  await invoke<unknown>("screen_share_revoke_draw", {
    viewer: parsePeer({ ...viewer }, "viewer"),
  }).catch(ignoreRefusals(["screen_share_not_drawing", "screen_share_not_live", "screen_share_not_in_call"]));
}

/** What a share's capture shares, for the sharer's draw overlay. */
export interface OverlayTarget {
  surface: "monitor" | "window" | "unknown";
  width: number;
  height: number;
  /** A native capture: the host knows the captured monitor's place itself. */
  native: boolean;
}

/** One stroke batch for the sharer's overlay: `key` names its stroke. */
export interface OverlayStroke {
  key: string;
  color: number;
  width: number;
  end: boolean;
  points: number[];
}

/**
 * Shows the sharer's draw overlay over the shared monitor (desktop only). Answers whether one
 * shows: a shared window, an unknown monitor or a platform without one keeps strokes on the
 * viewers' pictures only.
 */
export async function showDrawOverlay(target: OverlayTarget): Promise<boolean> {
  const shown = await invoke<unknown>("screen_share_overlay_show", {
    target: {
      surface: target.surface,
      width: Math.max(0, Math.trunc(target.width)),
      height: Math.max(0, Math.trunc(target.height)),
      native: target.native,
    },
  });
  return shown === true;
}

export async function hideDrawOverlay(): Promise<void> {
  await invoke<unknown>("screen_share_overlay_hide");
}

/** Hands the overlay stroke batches; nothing while it is closed. */
export async function drawOnOverlay(strokes: readonly OverlayStroke[]): Promise<void> {
  if (strokes.length === 0) return;
  await invoke<unknown>("screen_share_overlay_draw", { strokes: [...strokes] });
}

// -- Remote control's bridge --

/** Whether this share can be controlled, and the monitor it maps to. */
export interface ControlPrepare {
  availability: ControlAvailability;
  monitor: boolean;
}

/** Tells the host what the share captures; a window share refuses control. */
export async function prepareControl(target: OverlayTarget): Promise<ControlPrepare> {
  const value = await invoke<unknown>("screen_share_control_prepare", {
    target: {
      surface: target.surface,
      width: Math.max(0, Math.trunc(target.width)),
      height: Math.max(0, Math.trunc(target.height)),
      native: target.native,
    },
  });
  const prepare = record(value, "Control prepare");
  exactKeys(prepare, ["availability", "monitor"], "Control prepare");
  assertClosedValue(prepare.availability, CONTROL_AVAILABILITY, "Control prepare availability");
  if (typeof prepare.monitor !== "boolean") {
    throw new BridgeValidationError("Control prepare monitor");
  }
  return { availability: prepare.availability, monitor: prepare.monitor };
}

/** The sharer allows or declines `viewer`'s control request. */
export async function answerControlRequest(
  viewer: StreamPeer,
  allow: boolean,
  allowShortcuts: boolean,
): Promise<void> {
  await invoke<unknown>("screen_share_answer_control", {
    viewer: parsePeer({ ...viewer }, "viewer"),
    allow,
    allowShortcuts,
  }).catch(
    ignoreRefusals([
      "screen_share_no_control_request",
      "screen_share_control_unavailable",
      "screen_share_not_live",
      "screen_share_not_in_call",
    ]),
  );
}

/** The sharer takes control back from `viewer`. */
export async function revokeControl(viewer: StreamPeer): Promise<void> {
  await invoke<unknown>("screen_share_revoke_control", {
    viewer: parsePeer({ ...viewer }, "viewer"),
  }).catch(ignoreRefusals(["screen_share_not_controlling", "screen_share_not_live"]));
}

/** Stops control on this device's screen: the Stop pill. */
export async function stopControl(): Promise<void> {
  await invoke<unknown>("screen_share_stop_control").catch(
    ignoreRefusals(["screen_share_not_controlling", "screen_share_not_live"]),
  );
}

/** Asks the sharer of the watched screen whether this device may control it. */
export async function requestControl(subscription: number): Promise<void> {
  await invoke<unknown>("screen_share_request_control", { subscription });
}

/** One batch of this device's input while it controls the watched screen. */
export async function sendControlInput(
  subscription: number,
  events: readonly ControlInputEvent[],
): Promise<void> {
  if (events.length === 0) return;
  if (events.length > CONTROL_BATCH_MAX_EVENTS) {
    throw new BridgeValidationError("Control input batch is too large");
  }
  await invoke<unknown>("screen_share_send_control_input", {
    subscription,
    events: events.map((event) => ({
      kind: event.kind,
      modifiers: event.modifiers,
      x: Math.trunc(event.x),
      y: Math.trunc(event.y),
      code: Math.trunc(event.code),
      text: event.text,
    })),
  });
}

/** This device gives control of the watched screen back. */
export async function releaseControl(subscription: number): Promise<void> {
  await invoke<unknown>("screen_share_release_control", { subscription }).catch(
    ignoreRefusals(["screen_share_not_controlling", "screen_share_not_watching"]),
  );
}

/** Shows or closes the control glow and the Stop pill over the shared monitor. */
export async function showControlOverlay(
  target: OverlayTarget,
  active: boolean,
  name: string,
  glow: boolean,
  color: string,
  stopLabel: string,
  label: string,
): Promise<void> {
  await invoke<unknown>("screen_share_overlay_control", {
    target: {
      surface: target.surface,
      width: Math.max(0, Math.trunc(target.width)),
      height: Math.max(0, Math.trunc(target.height)),
      native: target.native,
    },
    active,
    indicator: { name, glow, color, stop: stopLabel, label },
  });
}

// -- Events of a share and of a subscription --

// -- Remote control --

/** Whether this device can inject remote input here. */
export const CONTROL_AVAILABILITY = [
  "ready",
  "accessibility",
  "wayland",
  "unverified",
  "elevated",
  "unsupported",
] as const;
export type ControlAvailability = (typeof CONTROL_AVAILABILITY)[number];

/** Why remote control ended. */
export const CONTROL_END_REASONS = [
  "released",
  "revoked",
  "controller_left",
  "idle",
  "flood",
  "app_locked",
  "chat_locked",
  "screen_locked",
  "share_ended",
  "replaced",
  "hotkey",
  "hook_lost",
] as const;
export type ControlEndReason = (typeof CONTROL_END_REASONS)[number];

/** Why a remote event was refused locally. */
export const CONTROL_BLOCKED_REASONS = ["elevated", "app_window"] as const;
export type ControlBlockedReason = (typeof CONTROL_BLOCKED_REASONS)[number];

/** What became of this device's control, or who controls a screen now. */
export const CONTROL_STATUSES = [
  "available",
  "unavailable",
  "granted",
  "declined",
  "revoked",
  "expired",
  "activity",
] as const;
export type ControlStatus = (typeof CONTROL_STATUSES)[number];

/** One control event as it crosses to Rust (`ControlEvent` in `video_media.rs`). */
export const CONTROL_EVENT_KIND = {
  move: 1,
  buttonDown: 2,
  buttonUp: 3,
  wheel: 4,
  keyDown: 5,
  keyUp: 6,
  text: 7,
} as const;
export const CONTROL_MODIFIER = { control: 1, alt: 2, shift: 4, meta: 8 } as const;
/** The portable keys a controller sends as codes; text goes as text. */
export const CONTROL_KEY = {
  enter: 1,
  backspace: 2,
  tab: 3,
  escape: 4,
  arrowLeft: 5,
  arrowRight: 6,
  arrowUp: 7,
  arrowDown: 8,
  f1: 9,
  f2: 10,
  f3: 11,
  f4: 12,
  f5: 13,
  f6: 14,
  f7: 15,
  f8: 16,
  f9: 17,
  f10: 18,
  f11: 19,
  f12: 20,
  control: 21,
  alt: 22,
  shift: 23,
  meta: 24,
  delete: 25,
  home: 26,
  end: 27,
  pageUp: 28,
  pageDown: 29,
  space: 30,
  q: 31,
  r: 32,
  x: 33,
  l: 34,
  a: 35,
  b: 36,
  c: 37,
  d: 38,
  e: 39,
  f: 40,
  g: 41,
  h: 42,
  i: 43,
  j: 44,
  k: 45,
  m: 46,
  n: 47,
  o: 48,
  p: 49,
  s: 50,
  t: 51,
  u: 52,
  v: 53,
  w: 54,
  y: 55,
  z: 56,
} as const;
/** The most events one batch carries. */
export const CONTROL_BATCH_MAX_EVENTS = 32;
/** The most characters one batch's text carries. */
export const CONTROL_TEXT_MAX_CHARS = 200;

/** One input event as the page batches it. */
export interface ControlInputEvent {
  kind: number;
  modifiers: number;
  x: number;
  y: number;
  code: number;
  text: string;
}

/** Who asks to control this device's screen and who controls it now. */
export interface ControlState {
  requests: readonly StreamPeer[];
  controller: StreamPeer | null;
  allowShortcuts: boolean;
  availability: ControlAvailability;
}

/** What a share tells its sharer. */
export type SharerEvent =
  | ({ type: "targets" } & EncoderTargets)
  | { type: "keyframe_wanted"; encoding: number }
  | { type: "notice"; notice: ShareNotice }
  | { type: "viewers"; viewers: StreamPeer[] }
  | { type: "capture_ended"; reason: CaptureEndReason }
  | { type: "sound_blocked" }
  | ({ type: "native_stats" } & NativeShareStats)
  | { type: "drawers"; requests: StreamPeer[]; drawing: Drawer[] }
  | { type: "stroke"; stroke: DrawnStroke }
  | ({ type: "controls" } & ControlState)
  | { type: "control_ended"; reason: ControlEndReason }
  | { type: "control_blocked"; reason: ControlBlockedReason }
  | { type: "ended"; reason: ShareEndReason };

/** The event a share's channel carried, or `null` when it is malformed. */
export function parseSharerEvent(value: unknown): SharerEvent | null {
  try {
    const event = record(value, "Sharer event");
    switch (event.type) {
      case "targets":
        exactKeys(event, ["type", "encoding", "bitrateBps", "fps", "resolution"], "Sharer event");
        assertSafeCount(event.encoding, "Sharer event encoding", 1);
        assertSafeCount(event.bitrateBps, "Sharer event bitrateBps", 4_294_967_295);
        assertRange(event.fps, 1, MAX_FPS, "Sharer event fps");
        assertClosedValue(event.resolution, SHARE_RESOLUTIONS, "Sharer event resolution");
        return {
          type: "targets",
          encoding: event.encoding,
          bitrateBps: event.bitrateBps,
          fps: event.fps,
          resolution: event.resolution,
        };
      case "keyframe_wanted":
        exactKeys(event, ["type", "encoding"], "Sharer event");
        assertSafeCount(event.encoding, "Sharer event encoding", 1);
        return { type: "keyframe_wanted", encoding: event.encoding };
      case "notice":
        exactKeys(event, ["type", "notice"], "Sharer event");
        assertClosedValue(event.notice, SHARE_NOTICES, "Sharer event notice");
        return { type: "notice", notice: event.notice };
      case "viewers":
        exactKeys(event, ["type", "viewers"], "Sharer event");
        return {
          type: "viewers",
          viewers: array(event.viewers, "Sharer event viewers").map((viewer) =>
            parsePeer(viewer, "Sharer event viewer"),
          ),
        };
      case "capture_ended":
        exactKeys(event, ["type", "reason"], "Sharer event");
        assertClosedValue(event.reason, CAPTURE_END_REASONS, "Sharer event reason");
        return { type: "capture_ended", reason: event.reason };
      case "sound_blocked":
        exactKeys(event, ["type"], "Sharer event");
        return { type: "sound_blocked" };
      case "drawers":
        exactKeys(event, ["type", "requests", "drawing"], "Sharer event");
        return {
          type: "drawers",
          requests: array(event.requests, "Sharer event requests").map((peer) =>
            parsePeer(peer, "Sharer event request"),
          ),
          drawing: array(event.drawing, "Sharer event drawing").map(parseDrawer),
        };
      case "stroke":
        exactKeys(event, ["type", "stroke"], "Sharer event");
        return { type: "stroke", stroke: parseDrawnStroke(event.stroke, "Sharer event stroke") };
      case "controls": {
        exactKeys(
          event,
          ["type", "requests", "controller", "allowShortcuts", "availability"],
          "Sharer event",
        );
        assertClosedValue(event.availability, CONTROL_AVAILABILITY, "Sharer event availability");
        if (typeof event.allowShortcuts !== "boolean") {
          throw new BridgeValidationError("Sharer event allowShortcuts");
        }
        return {
          type: "controls",
          requests: array(event.requests, "Sharer event requests").map((peer) =>
            parsePeer(peer, "Sharer event request"),
          ),
          controller:
            event.controller === null ? null : parsePeer(event.controller, "Sharer event controller"),
          allowShortcuts: event.allowShortcuts,
          availability: event.availability,
        };
      }
      case "control_ended":
        exactKeys(event, ["type", "reason"], "Sharer event");
        assertClosedValue(event.reason, CONTROL_END_REASONS, "Sharer event reason");
        return { type: "control_ended", reason: event.reason };
      case "control_blocked":
        exactKeys(event, ["type", "reason"], "Sharer event");
        assertClosedValue(event.reason, CONTROL_BLOCKED_REASONS, "Sharer event reason");
        return { type: "control_blocked", reason: event.reason };
      case "native_stats": {
        exactKeys(
          event,
          ["type", "windowMs", "captured", "encoded", "repeated", "sent", "way", "encoder"],
          "Sharer event",
        );
        for (const key of ["windowMs", "captured", "encoded", "repeated", "sent"] as const) {
          assertSafeCount(event[key], `Sharer event ${key}`, 4_294_967_295);
        }
        assertClosedValue(event.way, NATIVE_WAYS, "Sharer event way");
        assertClosedValue(event.encoder, NATIVE_ENCODERS, "Sharer event encoder");
        return {
          type: "native_stats",
          windowMs: event.windowMs as number,
          captured: event.captured as number,
          encoded: event.encoded as number,
          repeated: event.repeated as number,
          sent: event.sent as number,
          way: event.way,
          encoder: event.encoder,
        };
      }
      case "ended":
        exactKeys(event, ["type", "reason"], "Sharer event");
        assertClosedValue(event.reason, SHARE_END_REASONS, "Sharer event reason");
        return { type: "ended", reason: event.reason };
      default:
        return null;
    }
  } catch {
    return null;
  }
}

/** What a subscription tells its viewer, besides the frames. */
export type ViewerEvent =
  | { type: "info"; info: StreamInfo }
  | { type: "notice"; notice: ViewerNotice }
  | { type: "serving"; generation: string; encoding: number | null; reason: number }
  | { type: "draw"; status: DrawStatus; color: number }
  | { type: "stroke"; stroke: DrawnStroke }
  | {
      type: "control";
      status: ControlStatus;
      controller: StreamPeer | null;
      allowShortcuts: boolean;
    }
  | { type: "ended"; reason: WatchEndReason };

/** The event a subscription carried, or `null` when it is malformed. */
export function parseViewerEvent(value: unknown): ViewerEvent | null {
  try {
    const event = record(value, "Viewer event");
    switch (event.type) {
      case "info":
        exactKeys(event, ["type", "info"], "Viewer event");
        return { type: "info", info: parseStreamInfo(event.info, "Viewer event info") };
      case "notice":
        exactKeys(event, ["type", "notice"], "Viewer event");
        assertClosedValue(event.notice, VIEWER_NOTICES, "Viewer event notice");
        return { type: "notice", notice: event.notice };
      case "serving": {
        exactKeys(event, ["type", "generation", "encoding", "reason"], "Viewer event");
        assertGeneration(event.generation, "Viewer event generation");
        if (event.encoding !== null) assertSafeCount(event.encoding, "Viewer event encoding", 2);
        assertSafeCount(event.reason, "Viewer event reason", 65_535);
        return { type: "serving", generation: event.generation,
          encoding: event.encoding as number | null, reason: event.reason };
      }
      case "draw":
        exactKeys(event, ["type", "status", "color"], "Viewer event");
        assertClosedValue(event.status, DRAW_STATUSES, "Viewer event status");
        assertSafeCount(event.color, "Viewer event color", DRAW_COLORS - 1);
        return { type: "draw", status: event.status, color: event.color };
      case "stroke":
        exactKeys(event, ["type", "stroke"], "Viewer event");
        return { type: "stroke", stroke: parseDrawnStroke(event.stroke, "Viewer event stroke") };
      case "control":
        exactKeys(
          event,
          ["type", "status", "controller", "allowShortcuts"],
          "Viewer event",
        );
        assertClosedValue(event.status, CONTROL_STATUSES, "Viewer event status");
        if (typeof event.allowShortcuts !== "boolean") {
          throw new BridgeValidationError("Viewer event allowShortcuts");
        }
        return {
          type: "control",
          status: event.status,
          controller:
            event.controller === null ? null : parsePeer(event.controller, "Viewer event controller"),
          allowShortcuts: event.allowShortcuts,
        };
      case "ended":
        exactKeys(event, ["type", "reason"], "Viewer event");
        assertClosedValue(event.reason, WATCH_END_REASONS, "Viewer event reason");
        return { type: "ended", reason: event.reason };
      default:
        return null;
    }
  } catch {
    return null;
  }
}

/**
 * Holds events back until the command that opened their channel answered, so a caller hears from a
 * share or a subscription only once it holds its handle. `discard` drops what is held and what
 * follows.
 */
function eventGate<Event>(deliver: (event: Event) => void) {
  let held: Event[] | null = [];
  let discarded = false;
  return {
    push(event: Event): void {
      if (discarded) return;
      if (held === null) deliver(event);
      else held.push(event);
    },
    open(): void {
      const queued = held ?? [];
      held = null;
      for (const event of queued) deliver(event);
    },
    discard(): void {
      discarded = true;
      held = null;
    },
  };
}

/**
 * Runs `task` once the code that awaits the promise being returned has run its first turn: two
 * microtasks on, the first for the promise to settle, the second for the awaiting code.
 */
function afterCaller(task: () => void): void {
  queueMicrotask(() => queueMicrotask(task));
}

function isArrayBuffer(value: unknown): value is ArrayBuffer {
  return (
    value instanceof ArrayBuffer || Object.prototype.toString.call(value) === "[object ArrayBuffer]"
  );
}

function ignoreRefusals(codes: readonly string[]): (error: unknown) => void {
  return (error) => {
    if (!codes.includes(commandErrorCode(error))) throw error;
  };
}

// -- Settings and state --

export async function getScreenShareSettings(): Promise<ScreenShareSettings> {
  return invoke<unknown>("screen_share_settings").then(parseSettings);
}

/** Keeps "Help relay calls and streams" as `enabled` on this device, and applies it. */
/** Turns the built-in screen capture on or off (Windows, Settings > Voice). */
export async function setScreenShareNativeCapture(enabled: boolean): Promise<ScreenShareSettings> {
  assertBoolean(enabled, "enabled");
  return invoke<unknown>("screen_share_set_native_capture", { enabled }).then(parseSettings);
}

export async function setScreenShareHelpRelay(enabled: boolean): Promise<ScreenShareSettings> {
  assertBoolean(enabled, "enabled");
  return invoke<unknown>("screen_share_set_help_relay", { enabled }).then(parseSettings);
}

/**
 * Keeps the stream volume on this device and plays every stream this device watches at it at once.
 * Refused with `screen_share_invalid_settings` past 200 percent.
 */
export async function setScreenShareStreamVolume(
  volume: StreamVolume,
): Promise<ScreenShareSettings> {
  const { gainPercent, muted } = parseStreamVolume({ ...volume });
  return invoke<unknown>("screen_share_set_stream_volume", { gainPercent, muted }).then(
    parseSettings,
  );
}

export async function getScreenShareState(): Promise<ScreenShareState> {
  return invoke<unknown>("screen_share_state").then(parseScreenShareState);
}

/** Where a page media error came from. */
export type MediaErrorSource = "camera" | "microphone" | "screen" | "encoder" | "decoder";

/**
 * Forwards one page media error into the host's lifecycle log (slice M0): a closed source and the
 * DOM error's name and code, never its message, keys or content.
 */
export async function reportMediaError(input: {
  source: MediaErrorSource;
  name: string;
  code?: string;
}): Promise<void> {
  await invoke("screen_share_report_media_error", { error: input });
}

/** A whole number within the host's bound: it refuses a line with a fraction or past a bound. */
function bounded(value: number, max: number, min = 0): number {
  return Number.isFinite(value) ? Math.min(Math.max(Math.round(value), min), max) : min;
}

/**
 * Writes one 10 s lifecycle line: numbers and closed words, never text. Every field the host's
 * `MediaStatsInput` takes is sent, whole and within its bounds: it refuses a line that is not.
 */
export async function reportMediaStats(stats: MediaStats): Promise<void> {
  const { track, encoding, path } = stats;
  const count = (value: number | undefined) => bounded(value ?? 0, 1_000_000);
  const fps = (value: number) => bounded(value, 240);
  const ms = (value: number | undefined) => bounded(value ?? 0, 3_600_000);
  const size = (value: number) => bounded(value, MAX_DIMENSION, 1);
  const { deliveredWidth, deliveredHeight } = stats;
  const delivered = deliveredWidth === null || deliveredHeight === null
    ? null : { width: size(deliveredWidth), height: size(deliveredHeight) };
  await invoke("screen_share_report_stats", {
    stats: {
      track,
      encoding,
      captureFps: fps(stats.captureFps),
      encodeFps: fps(stats.encodeFps),
      encodeMs: bounded(stats.encodeMs, 60_000),
      bitrateBps: bounded(stats.bitrateBps, 100_000_000),
      keyframes: count(stats.keyframes),
      droppedFrames: count(stats.droppedFrames),
      deliveredWidth: delivered?.width ?? null,
      deliveredHeight: delivered?.height ?? null,
      askedWidth: size(stats.askedWidth),
      askedHeight: size(stats.askedHeight),
      droppedEncoderQueue: count(stats.droppedEncoderQueue),
      droppedPipeline: count(stats.droppedPipeline),
      droppedHost: count(stats.droppedHost),
      bitsPerPixel: Number.isFinite(stats.bitsPerPixel)
        ? Math.min(Math.max(stats.bitsPerPixel, 0), 100) : 0,
      receivedFps: fps(stats.receivedFps),
      decodedFps: fps(stats.decodedFps),
      delayMs: ms(stats.delayMs),
      frozenMs: ms(stats.frozenMs),
      frozenCount: bounded(stats.frozenCount, 65_535),
      keyframesAsked: count(stats.keyframesAsked),
      keyframesAnswered: count(stats.keyframesAnswered),
      keyframeWaitMs: ms(stats.keyframeWaitMs),
      decoderErrors: count(stats.decoderErrors),
      droppedDecode: count(stats.droppedDecode),
      droppedBatches: count(stats.droppedBatches),
      rewatches: count(stats.rewatches),
      path,
    },
  });
}

/** A page error's short token: its DOM name and numeric code, nothing else. */
function mediaErrorToken(value: string): string | undefined {
  const token = value.replace(/[^A-Za-z0-9_.-]/g, "").slice(0, 64);
  return token.length === 0 ? undefined : token;
}

/** Forwards a caught page media error without its message text or content. */
export function reportPageMediaError(source: MediaErrorSource, error: unknown): void {
  const name = error instanceof Error ? error.name : "UnknownError";
  const raw = (error as { code?: unknown } | null)?.code;
  const code = typeof raw === "number" || typeof raw === "string" ? String(raw) : undefined;
  void reportMediaError({
    source,
    name: mediaErrorToken(name) ?? "UnknownError",
    ...(code === undefined ? {} : { code: mediaErrorToken(code) ?? "unknown" }),
  }).catch(() => undefined);
}

/**
 * Stops every publication and every subscription Rust still holds although no session of this page
 * does: the page was reloaded, so nobody encodes the share's frames or shows the stream. Ask once,
 * as the page starts. Where nothing is held it does nothing.
 */
export async function stopOrphanedScreenShares(): Promise<void> {
  // A reloaded page has no grant left, so any overlay it left is an orphan too.
  await hideDrawOverlay().catch(() => undefined);
  const state = await getScreenShareState();
  const gone = ["screen_share_not_live", "screen_share_not_watching", "screen_share_not_in_call"];
  const ignoreGone = ignoreRefusals(gone);
  for (const live of state.live) {
    await invoke<unknown>("screen_share_stop", { track: live.track }).catch(ignoreGone);
  }
  await invoke<unknown>("screen_share_unsubscribe_all").catch(ignoreGone);
}

/**
 * Who shares their screen in a voice channel, this device included: the LIVE badge every reader of
 * the channel shows, in the channel or not. Ask again at a `spaceChannel` invalidation.
 */
export async function getScreenShareStreamers(
  spaceId: string,
  channelId: string,
): Promise<StreamPeer[]> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("screen_share_streamers", { spaceId, channelId }).then((value) => {
    const answer = record(value, "Screen share streamers");
    exactKeys(answer, ["streamers"], "Screen share streamers");
    return array(answer.streamers, "Screen share streamers").map((streamer) =>
      parsePeer(streamer, "Screen share streamer"),
    );
  });
}

/** The page is about to call `getDisplayMedia` for a click of the user's. */
export async function armScreenCapture(): Promise<void> {
  await invoke<unknown>("screen_share_arm_capture");
}

/** The page's `getDisplayMedia` settled, whichever way. */
export async function disarmScreenCapture(): Promise<void> {
  await invoke<unknown>("screen_share_disarm_capture");
}

/** Hands on the screen share state at every well-formed change. */
export function listenForScreenShareChanges(
  onChanged: (state: ScreenShareState) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(SCREEN_SHARE_CHANGED_EVENT, (message) => {
    let state: ScreenShareState;
    try {
      state = parseScreenShareState(message.payload);
    } catch {
      return;
    }
    onChanged(state);
  });
}

// -- Sharing --

export interface SharerHandlers {
  /** What to encode at now, for one encoding: the share sends it at the start and at each change. */
  onTargets(targets: EncoderTargets): void;
  /** Encode the next frame of this encoding as a keyframe. */
  onKeyframeWanted(encoding: number): void;
  onNotice(notice: ShareNotice): void;
  /** Everyone who watches now, relayed viewers included. */
  onViewers(viewers: StreamPeer[]): void;
  /** A native capture stopped on its own; the share's `onEnded` follows. */
  onCaptureEnded?(reason: CaptureEndReason): void;
  /**
   * The share's sound heard nothing while other apps played: on macOS most likely "System Audio
   * Recording Only" refused or taken back. Told once until sound comes again.
   */
  onSoundBlocked?(): void;
  /** A native capture's numbers, every 10 s (Windows). */
  onNativeStats?(stats: NativeShareStats): void;
  /** Who asks to draw on this screen, oldest first, and who draws now: at every change. */
  onDrawers?(requests: StreamPeer[], drawing: Drawer[]): void;
  /** A stroke batch an allowed viewer drew, for the overlay. */
  onStroke?(stroke: DrawnStroke): void;
  /** Who asks to control this screen and who controls it now, at every change. */
  onControls?(controls: ControlState): void;
  /** Remote control ended, for the notice after it. */
  onControlEnded?(reason: ControlEndReason): void;
  /** A remote event was refused locally, for the sharer's notice. */
  onControlBlocked?(reason: ControlBlockedReason): void;
  /** The share is over, whichever way; no other handler is called after it. */
  onEnded(reason: ShareEndReason): void;
}

export interface ShareHandle {
  readonly track: MediaTrack;
  /** The share's number, as decimal text (`BigInt(handle.generation)` for a frame header). */
  readonly generation: string;
  /**
   * Hands the share one batch of frame messages (`screenShareFrame.ts`) and says what became of
   * each, in order. An empty batch sends nothing.
   */
  push(messages: readonly ArrayBuffer[]): Promise<PushOutcome[]>;
  /** Hands the share one already-laid-out batch (`screenShareFrame.ts`), untouched. */
  pushBatch(batch: ArrayBuffer): Promise<PushOutcome[]>;
  /** The quality, or what the encoder produces, changed, or the sound was turned on or off. */
  update(settings: ShareSettings): Promise<void>;
  /** Stops this publication; a share that is over already is no error. */
  stop(): Promise<void>;
}

function dispatchSharerEvent(event: SharerEvent, handlers: SharerHandlers): void {
  switch (event.type) {
    case "targets":
      handlers.onTargets({
        encoding: event.encoding,
        bitrateBps: event.bitrateBps,
        fps: event.fps,
        resolution: event.resolution,
      });
      return;
    case "keyframe_wanted":
      handlers.onKeyframeWanted(event.encoding);
      return;
    case "notice":
      handlers.onNotice(event.notice);
      return;
    case "viewers":
      handlers.onViewers(event.viewers);
      return;
    case "capture_ended":
      handlers.onCaptureEnded?.(event.reason);
      return;
    case "sound_blocked":
      handlers.onSoundBlocked?.();
      return;
    case "native_stats": {
      const { type: _type, ...stats } = event;
      handlers.onNativeStats?.(stats);
      return;
    }
    case "drawers":
      handlers.onDrawers?.(event.requests, event.drawing);
      return;
    case "stroke":
      handlers.onStroke?.(event.stroke);
      return;
    case "controls":
      handlers.onControls?.({
        requests: event.requests,
        controller: event.controller,
        allowShortcuts: event.allowShortcuts,
        availability: event.availability,
      });
      return;
    case "control_ended":
      handlers.onControlEnded?.(event.reason);
      return;
    case "control_blocked":
      handlers.onControlBlocked?.(event.reason);
      return;
    case "ended":
      handlers.onEnded(event.reason);
  }
}

/**
 * A share's event channel: events wait until the command that opened it answered (`opened`), none
 * reaches the handlers after the end, and a refused start (`refused`) delivers nothing.
 */
function sharerChannel(handlers: SharerHandlers) {
  let over = false;
  const gate = eventGate<SharerEvent>((event) => {
    if (over) return;
    over = event.type === "ended";
    dispatchSharerEvent(event, handlers);
  });
  const events = new Channel<unknown>();
  events.onmessage = (message) => {
    const event = parseSharerEvent(message);
    if (event !== null) gate.push(event);
  };
  return {
    events,
    isOver: () => over,
    opened: () => afterCaller(gate.open),
    refused() {
      gate.discard();
      events.onmessage = () => undefined;
    },
  };
}

/** A start's answer: the share's number. */
function parseStarted(value: unknown): string {
  const answer = record(value, "Screen share started");
  exactKeys(answer, ["generation"], "Screen share started");
  assertGeneration(answer.generation, "Screen share started generation");
  return answer.generation;
}

/** Stops one publication; one that is over already is no error. */
async function stopPublication(track: MediaTrack): Promise<void> {
  await invoke<unknown>("screen_share_stop", { track }).catch(
    ignoreRefusals(["screen_share_not_live", "screen_share_not_in_call"]),
  );
}

/** The batch a push sends: every record on subscription 0, batch number 0. */
function pushBatch(messages: readonly ArrayBuffer[]): ArrayBuffer {
  return encodeFrameBatch(
    0,
    messages.map((message) => ({ subscription: 0, message })),
  );
}

/**
 * Goes live on `track` in the call this device is in. The first event is the targets to encode at.
 * Refused with `screen_share_not_in_call`, `screen_share_no_speak_standing`,
 * `screen_share_already_live`, `screen_share_sound_unavailable` (sound asked for where it cannot be
 * captured) or `app_locked`.
 */
export async function startPublication(
  track: MediaTrack,
  settings: ShareSettings,
  handlers: SharerHandlers,
  encoder: EncoderReport,
): Promise<ShareHandle> {
  assertClosedValue(track, MEDIA_TRACKS, "track");
  const argument = shareSettingsArgument(settings);
  const channel = sharerChannel(handlers);
  let generation: string;
  try {
    generation = parseStarted(
      await invoke<unknown>("screen_share_start", {
        track,
        settings: argument,
        events: channel.events,
        encoder,
      }),
    );
  } catch (error) {
    channel.refused();
    throw error;
  }
  channel.opened();
  /** Hands one laid-out batch to the host and reads one outcome per record. */
  const pushRaw = async (batch: ArrayBuffer): Promise<PushOutcome[]> => {
    if (channel.isOver()) return [];
    const outcomes = await invoke<unknown>(
      "screen_share_push_frames",
      isAndroidRuntime() ? { frames: encodeBase64(new Uint8Array(batch)) } : batch,
    );
    const answer = array(outcomes, "Screen share push outcomes");
    return answer.map((outcome) => {
      assertClosedValue(outcome, PUSH_OUTCOMES, "Screen share push outcome");
      return outcome as PushOutcome;
    });
  };
  return {
    track,
    generation,
    async push(messages) {
      if (channel.isOver() || messages.length === 0) return [];
      return pushRaw(pushBatch(messages));
    },
    pushBatch(batch) {
      return pushRaw(batch);
    },
    async update(next) {
      await invoke<unknown>("screen_share_update", {
        track,
        settings: shareSettingsArgument(next),
      });
    },
    stop: () => stopPublication(track),
  };
}

// -- Sharing natively (macOS, Windows) --

/** What a native share captures: the Go Live modal's choice. */
export interface NativeShareRequest {
  surface: "monitor" | "window";
  quality: ShareQuality;
  /** Include the sound the system plays, without Hub's own. */
  sound: boolean;
  /** The source picked in the app's own picker (`NativeSource.id`, Windows); absent on macOS. */
  source?: string;
}

/** One screen or window the app's own picker offers (Windows). */
export interface NativeSource {
  /** What `startNativeScreenShare` and `changeSource` take to share it. */
  id: string;
  surface: "monitor" | "window";
  /** A window's title; empty for a screen. */
  title: string;
  /** A screen's number, from 1, the primary one first; `null` for a window. */
  number: number | null;
  width: number;
  height: number;
  minimized: boolean;
  /** A PNG data URL of it; `null` when it could not be drawn (a minimized window). */
  thumbnail: string | null;
}

const NATIVE_SOURCE_ID = /^(m:[0-9]{1,4}:[0-9]{1,4}|w:-?[0-9]{1,20})$/u;
const PNG_DATA_URL = "data:image/png;base64,";
const MAX_SOURCE_TITLE = 1_024;

function parseNativeSource(value: unknown): NativeSource {
  const context = "Native share source";
  const source = record(value, context);
  exactKeys(
    source,
    ["id", "surface", "title", "number", "width", "height", "minimized", "thumbnail"],
    context,
  );
  if (typeof source.id !== "string" || !NATIVE_SOURCE_ID.test(source.id)) {
    throw new BridgeValidationError(`${context} id is not one`);
  }
  assertClosedValue(source.surface, SURFACES, `${context} surface`);
  if (typeof source.title !== "string" || source.title.length > MAX_SOURCE_TITLE) {
    throw new BridgeValidationError(`${context} title is not text`);
  }
  if (source.number !== null) assertSafeCount(source.number, `${context} number`, 64);
  assertSafeCount(source.width, `${context} width`, 65_535);
  assertSafeCount(source.height, `${context} height`, 65_535);
  assertBoolean(source.minimized, `${context} minimized`);
  if (
    source.thumbnail !== null &&
    (typeof source.thumbnail !== "string" || !source.thumbnail.startsWith(PNG_DATA_URL))
  ) {
    throw new BridgeValidationError(`${context} thumbnail is not a PNG`);
  }
  return {
    id: source.id,
    surface: source.surface,
    title: source.title,
    number: source.number,
    width: source.width,
    height: source.height,
    minimized: source.minimized,
    thumbnail: source.thumbnail,
  };
}

/** The screens or windows the app's own picker offers now, with thumbnails (Windows). */
export async function listNativeSources(surface: "monitor" | "window"): Promise<NativeSource[]> {
  assertClosedValue(surface, SURFACES, "surface");
  const list = await invoke<unknown>("screen_share_native_sources", { request: { surface } });
  return array(list, "Native share sources").map(parseNativeSource);
}

/** Only the local publisher may request this bounded sample, by generation. */
export type NativePreview = Pick<NativeSource, "surface" | "title" | "number" | "width" | "height"> & {
  nv12: Uint8Array | null;
};

export const PREVIEW_WIDTH = 256;
export const PREVIEW_HEIGHT = 144;
const PREVIEW_BYTES = PREVIEW_WIDTH * PREVIEW_HEIGHT * 3 / 2;

export async function getNativeSharePreview(generation: string): Promise<NativePreview> {
  const context = "Native share preview";
  assertGeneration(generation, context);
  const source = record(await invoke<unknown>("screen_share_native_preview", { generation }), context);
  exactKeys(source, ["surface", "title", "number", "width", "height", "nv12"], context);
  assertClosedValue(source.surface, SURFACES, context);
  assertRange(source.width, 1, 65_535, context);
  assertRange(source.height, 1, 65_535, context);
  if (source.number !== null) assertRange(source.number, 1, 64, context);
  if (typeof source.title !== "string" || source.title.length > MAX_SOURCE_TITLE) {
    throw new BridgeValidationError("Invalid native preview title");
  }
  let nv12: Uint8Array | null = null;
  if (source.nv12 !== null) {
    if (typeof source.nv12 !== "string" || source.nv12.length !== PREVIEW_BYTES * 4 / 3) {
      throw new BridgeValidationError("Invalid native preview size");
    }
    const raw = atob(source.nv12);
    if (raw.length !== PREVIEW_BYTES) throw new BridgeValidationError("Incomplete native preview");
    nv12 = new Uint8Array(PREVIEW_BYTES);
    for (let i = 0; i < raw.length; i++) nv12[i] = raw.charCodeAt(i);
  }
  return { surface: source.surface, title: source.title, number: source.number,
    width: source.width, height: source.height, nv12 };
}

export interface NativeShareHandle {
  /** The share's number, as decimal text. */
  readonly generation: string;
  /**
   * Shares `source` (the app's own picker's choice, Windows), or else shows the system's picker
   * again; the stream goes on with what is picked. Refused with `screen_share_capture_cancelled`
   * when the picker is closed, which changes nothing.
   */
  changeSource(source?: string): Promise<void>;
  /** A new quality, or the sound turned on or off: the capture starts over with it. */
  update(change: { quality: ShareQuality; sound: boolean }): Promise<void>;
  /** Stops the share and its capture; a share that is over already is no error. */
  stop(): Promise<void>;
}

const SURFACES = ["monitor", "window"] as const;

/**
 * Shows the system's picker for a screen or a window and goes live in the call this device is in
 * with what is picked; Rust captures and encodes it. A native share is always the screen track. The
 * first event is the targets. Refused with `screen_share_capture_cancelled` (the picker was
 * closed), `screen_share_capture_denied` (Screen Recording is not allowed),
 * `screen_share_capture_failed`, `screen_share_capture_unavailable`, and as `startPublication` is.
 */
export async function startNativeScreenShare(
  request: NativeShareRequest,
  handlers: SharerHandlers,
): Promise<NativeShareHandle> {
  assertClosedValue(request.surface, SURFACES, "surface");
  assertBoolean(request.sound, "sound");
  const argument = {
    surface: request.surface,
    quality: parseQuality({ ...request.quality }, "Share quality"),
    sound: request.sound,
    ...(request.source === undefined ? {} : { source: request.source }),
  };
  const channel = sharerChannel(handlers);
  let generation: string;
  try {
    generation = parseStarted(
      await invoke<unknown>("screen_share_start_native", {
        request: argument,
        events: channel.events,
      }),
    );
  } catch (error) {
    channel.refused();
    throw error;
  }
  channel.opened();
  return {
    generation,
    async changeSource(source) {
      await invoke<unknown>("screen_share_change_source_native", {
        request: source === undefined ? {} : { source },
      });
    },
    async update(change) {
      assertBoolean(change.sound, "sound");
      const quality = parseQuality({ ...change.quality }, "Share quality");
      await invoke<unknown>("screen_share_update_native", {
        request: { quality, sound: change.sound },
      });
    },
    stop: () => stopPublication("screen"),
  };
}

/**
 * Closes the system's picker as cancelled, if one is open: the start or the change of source that
 * waits on it is refused as `screen_share_capture_cancelled`.
 */
export async function cancelNativeScreenSharePick(): Promise<void> {
  await invoke<unknown>("screen_share_cancel_pick_native");
}

/** Opens System Settings where Hub may be allowed to record the screen (macOS). */
export async function openScreenRecordingSettings(): Promise<void> {
  await invoke<unknown>("screen_share_open_capture_settings");
}

// -- Watching --

/** One frame of a subscription, in order, whole and checked. */
export interface ViewerFrame {
  keyframe: boolean;
  codec: ScreenShareCodec;
  track: MediaTrack;
  encoding: number;
  temporal: number;
  /** The share's number, as the frame header carries it. */
  generation: bigint;
  /** The wire sequence: grows by one for a frame after a frame, jumps where frames were skipped. */
  sequence: number;
  timestampUs: number;
  /** The publisher's Unix capture time in microseconds, 0 when unknown. */
  captureUnixUs: number;
  /** The frame's own message: transfer it to the decoder. The frame starts at `payloadOffset`. */
  message: ArrayBuffer;
  payloadOffset: number;
}

export interface WatchHandlers {
  /** The stream this subscription gets: at the start and at every change. */
  onInfo(info: StreamInfo): void;
  onFrame(frame: ViewerFrame): void;
  onNotice(notice: ViewerNotice): void;
  /** The publisher lowered this subscription from what it asked. */
  onServing?(serving: { generation: string; encoding: number | null; reason: number }): void;
  /** The publisher's answer to this device's request to draw, or a change of it. */
  onDraw?(status: DrawStatus, color: number): void;
  /** A stroke batch another viewer drew, relayed by the publisher. */
  onStroke?(stroke: DrawnStroke): void;
  /** This device's control, or who controls the screen now. */
  onControl?(
    status: ControlStatus,
    controller: StreamPeer | null,
    allowShortcuts: boolean,
  ): void;
  /** Frames of this subscription came that this page cannot read; a keyframe was asked for. */
  onUnreadable?(): void;
  /** The subscription is over, whichever way; no other handler is called after it. */
  onEnded(reason: WatchEndReason): void;
}

export interface WatchHandle {
  readonly sharer: StreamPeer;
  readonly track: MediaTrack;
  /** The host-made number this subscription is known by. */
  readonly subscription: number;
  /** Another encoding, temporal limit or tile height; `encoding: null` pauses the video. */
  setWant(want: WatchWant): Promise<void>;
  /** The decoder needs a keyframe. */
  requestKeyframe(): Promise<void>;
  /**
   * Asks the publisher whether this device may draw on its screen; the answer comes to `onDraw`.
   * Refused with `screen_share_draw_too_soon` within ten seconds of the last no.
   */
  requestDraw(): Promise<void>;
  /** One batch of a stroke this device draws; dropped unless drawing is allowed. */
  sendStroke(batch: StrokeBatch): void;
  /** Asks the publisher whether this device may control the screen; its answer is an event. */
  requestControl(): Promise<void>;
  /** One batch of this device's input while it controls; dropped unless control is granted. */
  sendControlInput(events: readonly ControlInputEvent[]): void;
  /** This device gives control back. */
  releaseControl(): Promise<void>;
  /** The subscription's path, counted frames and measured bitrate. */
  status(): Promise<SubscriptionStatus>;
  /** How many frames wait in the decoder and how many it has drawn; sent in the next acknowledgement. */
  reportDecoder(queuedFrames: number, decodedFrames?: number): void;
  /** Stops watching. Nothing is delivered afterwards; one that is over already is no error. */
  stop(): Promise<void>;
}

/** One live subscription of this page, by the host's number. */
interface Subscription {
  handlers: WatchHandlers;
  gate: { push(event: ViewerEvent | ViewerFrame): void; open(): void; discard(): void };
  over: boolean;
  /** Frames handed to `onFrame` since the subscription started. */
  delivered: number;
  /** The last `decoded` sent in an acknowledgement. */
  acknowledgedDelivered: number;
  /** The decoder's queue as last reported, for the next acknowledgement. */
  queued: number | null;
  /** The decoder's drawn pictures as last reported, and what was acknowledged. */
  decoded: number | null;
  acknowledgedDecoded: number;
}

const subscriptions = new Map<number, Subscription>();

/** The one frames channel of this page, opened on the first subscription. */
let framesChannel: Channel<unknown> | null = null;
let openingFrames: Promise<Channel<unknown>> | null = null;
/** Messages for a subscription that was not registered yet: the host may answer before the id. */
const heldMessages = new Map<number, unknown[]>();
/** How many messages one unregistered subscription may hold; the oldest go first. */
export const MAX_HELD_MESSAGES = 8;
/** How many stopped subscription ids are remembered, so their late events are dropped unheld. */
const RETIRED_SUBSCRIPTIONS = 64;
const retiredSubscriptions = new Set<number>();

/** Remembers a stopped subscription; its last events arrive after no one waits for them. */
function retireSubscription(subscription: number): void {
  retiredSubscriptions.delete(subscription);
  retiredSubscriptions.add(subscription);
  const oldest = retiredSubscriptions.values().next().value;
  if (retiredSubscriptions.size > RETIRED_SUBSCRIPTIONS && oldest !== undefined) {
    retiredSubscriptions.delete(oldest);
  }
}

function parseSubscriptionEvent(value: unknown): { subscription: number; event: ViewerEvent } | null {
  try {
    const message = record(value, "Subscription event");
    exactKeys(message, ["subscription", "event"], "Subscription event");
    assertSafeCount(message.subscription, "Subscription event subscription");
    const event = parseViewerEvent(message.event);
    return event === null ? null : { subscription: message.subscription, event };
  } catch {
    return null;
  }
}

function deliverEvent(subscription: Subscription, event: ViewerEvent): void {
  if (subscription.over) return;
  if (event.type === "ended") subscription.over = true;
  subscription.gate.push(event);
}

function deliverFrame(subscription: Subscription, frame: ViewerFrame): void {
  if (subscription.over) return;
  subscription.delivered += 1;
  subscription.gate.push(frame);
}

function acknowledge(batch: number, subscriptionsInBatch: readonly number[]): void {
  const queues = new Set<number>(subscriptionsInBatch);
  for (const [id, subscription] of subscriptions) {
    if (subscription.queued !== null) queues.add(id);
  }
  const report = [...queues].flatMap((id) => {
    const subscription = subscriptions.get(id);
    if (subscription === undefined) return [];
    const delivered = subscription.delivered - subscription.acknowledgedDelivered;
    const decoded = subscription.decoded === null
      ? delivered
      : Math.max(0, subscription.decoded - subscription.acknowledgedDecoded);
    subscription.acknowledgedDelivered = subscription.delivered;
    if (subscription.decoded !== null) subscription.acknowledgedDecoded = subscription.decoded;
    const entry = { subscription: id, queued: subscription.queued ?? 0, decoded };
    subscription.queued = null;
    return [entry];
  });
  void invoke<unknown>("screen_share_ack_frames", { batch, queues: report }).catch(
    () => undefined,
  );
}

/** Frames of `subscription` could not be read: asks the host for a keyframe, and tells it. */
function requestSubscriptionKeyframe(subscription: number): void {
  const entry = subscriptions.get(subscription);
  if (entry?.over === false) entry.handlers.onUnreadable?.();
  void invoke<unknown>("screen_share_request_keyframe", { subscription }).catch(
    () => undefined,
  );
}

function receiveBatch(buffer: ArrayBuffer): void {
  const batch = readFrameBatch(buffer);
  if (batch === null) {
    // A batch this page cannot read may have carried any subscription's
    // frames: acknowledge it so the host's flow control moves on, and start
    // every decoder again at a keyframe.
    const number = readFrameBatchNumber(buffer);
    if (number === null) return;
    acknowledge(number, []);
    for (const id of subscriptions.keys()) requestSubscriptionKeyframe(id);
    return;
  }
  const inBatch: number[] = [];
  for (const record of batch.records) {
    const subscription = subscriptions.get(record.subscription);
    if (subscription === undefined) continue;
    inBatch.push(record.subscription);
    const frame = readFrameMessage(buffer, record.messageOffset, record.messageLength);
    if (frame === null) {
      requestSubscriptionKeyframe(record.subscription);
      continue;
    }
    // The decoder moves each frame's own buffer to its worker
    // (`streamDecoder.decode` transfers it), so a record must be a buffer of its own: a view over
    // the batch would move the whole batch and detach it for the records after this one. The copy
    // is made only once the record is known to hold a frame this page plays.
    const message = buffer.slice(record.messageOffset, record.messageOffset + record.messageLength);
    deliverFrame(subscription, {
      ...frame.header,
      message,
      payloadOffset: frame.payloadOffset,
    });
  }
  acknowledge(batch.number, inBatch);
}

function dispatchMessage(message: unknown): void {
  if (isArrayBuffer(message)) {
    receiveBatch(message);
    return;
  }
  const parsed = parseSubscriptionEvent(message);
  if (parsed === null) return;
  const subscription = subscriptions.get(parsed.subscription);
  if (subscription === undefined) {
    if (retiredSubscriptions.has(parsed.subscription)) return;
    const held = heldMessages.get(parsed.subscription) ?? [];
    held.push(message);
    if (held.length > MAX_HELD_MESSAGES) held.shift();
    heldMessages.set(parsed.subscription, held);
    return;
  }
  deliverEvent(subscription, parsed.event);
}

/** Opens the page's one frames channel, or returns the open one. */
function ensureFramesChannel(): Promise<Channel<unknown>> {
  if (framesChannel !== null) return Promise.resolve(framesChannel);
  if (openingFrames !== null) return openingFrames;
  const frames = new Channel<unknown>();
  frames.onmessage = dispatchMessage;
  openingFrames = invoke<unknown>("screen_share_open_frames", { frames })
    .then(() => {
      framesChannel = frames;
      openingFrames = null;
      return frames;
    })
    .catch((error: unknown) => {
      openingFrames = null;
      frames.onmessage = () => undefined;
      throw error;
    });
  return openingFrames;
}

/**
 * Forgets this page's frames channel and its subscriptions, for a page that tears its media down
 * on purpose (the preview's world switch). The host ends the old subscriptions when the next
 * `screen_share_open_frames` arrives.
 */
export function closeScreenShareFrames(): void {
  if (framesChannel !== null) framesChannel.onmessage = () => undefined;
  framesChannel = null;
  openingFrames = null;
  subscriptions.clear();
  heldMessages.clear();
  retiredSubscriptions.clear();
}

/** A subscription's answer: the host-made number. */
function parseSubscription(value: unknown): number {
  const answer = record(value, "Screen share subscription");
  exactKeys(answer, ["subscription"], "Screen share subscription");
  assertSafeCount(answer.subscription, "Screen share subscription");
  if (answer.subscription === 0) throw new BridgeValidationError("subscription 0 is no subscription");
  return answer.subscription;
}

function wantArgument(want: WatchWant): WatchWant {
  if (want.encoding !== null && want.encoding !== 0 && want.encoding !== 1) {
    throw new BridgeValidationError("want encoding is invalid");
  }
  assertSafeCount(want.maxTemporal, "want maxTemporal", 2);
  assertSafeCount(want.maxHeight, "want maxHeight", MAX_DIMENSION);
  return { encoding: want.encoding, maxTemporal: want.maxTemporal, maxHeight: want.maxHeight };
}

function parseStatus(value: unknown): SubscriptionStatus {
  const status = record(value, "Subscription status");
  exactKeys(
    status,
    [
      "sharer",
      "track",
      "generation",
      "parent",
      "depth",
      "path",
      "parentRttMs",
      "measuredBps",
      "behind",
      "totals",
    ],
    "Subscription status",
  );
  if (typeof status.behind !== "boolean") {
    throw new BridgeValidationError("Subscription status behind is invalid");
  }
  const totals = record(status.totals, "Subscription totals");
  exactKeys(
    totals,
    [
      "receivedFrames",
      "receivedBytes",
      "skippedFrames",
      "lateFrames",
      "reparents",
      "relayedFrames",
      "relayDropped",
      "relaySkips",
    ],
    "Subscription totals",
  );
  const count = (value: unknown, field: string, max = Number.MAX_SAFE_INTEGER) => {
    assertSafeCount(value, field, max);
    return value;
  };
  return {
    sharer: parsePeer(status.sharer, "Subscription status sharer"),
    track: parseTrack(status.track, "Subscription status track"),
    generation:
      status.generation === null
        ? null
        : (() => {
            assertGeneration(status.generation, "Subscription status generation");
            return status.generation as string;
          })(),
    parent:
      status.parent === null ? null : parsePeer(status.parent, "Subscription status parent"),
    depth: status.depth === null ? null : count(status.depth, "Subscription depth", 255),
    path:
      status.path === null
        ? null
        : (() => {
            assertClosedValue(status.path, ["direct", "relay", "unknown"], "Subscription path");
            return status.path as "direct" | "relay" | "unknown";
          })(),
    parentRttMs: status.parentRttMs === null ? null : count(status.parentRttMs, "Parent RTT"),
    measuredBps: status.measuredBps === null ? null : count(status.measuredBps, "Measured bps"),
    behind: status.behind,
    totals: {
      receivedFrames: count(totals.receivedFrames, "Totals receivedFrames"),
      receivedBytes: count(totals.receivedBytes, "Totals receivedBytes"),
      skippedFrames: count(totals.skippedFrames, "Totals skippedFrames"),
      lateFrames: count(totals.lateFrames, "Totals lateFrames"),
      reparents: count(totals.reparents, "Totals reparents"),
      relayedFrames: count(totals.relayedFrames, "Totals relayedFrames"),
      relayDropped: count(totals.relayDropped, "Totals relayDropped"),
      relaySkips: count(totals.relaySkips, "Totals relaySkips"),
    },
  };
}

/**
 * Subscribes to `sharer`'s `track` on the page's one frames channel, which it opens first if
 * needed. `decoders` lists the codecs this device decodes; a sharer whose codec is not among them
 * refuses the watch. When the host's frames mux is gone (`screen_share_no_frames_channel`: it
 * closed, or another account's page took it) the page forgets its dead channel and opens a new one
 * once, which ends the old subscriptions on the host. Refused with `screen_share_not_in_call`,
 * `screen_share_already_watching`, `screen_share_sharer_unreachable`, `screen_share_blocked`,
 * `screen_share_own_stream`, `screen_share_no_frames_channel` or `app_locked`.
 */
export async function subscribe(
  sharer: StreamPeer,
  track: MediaTrack,
  want: WatchWant,
  decoders: readonly ScreenShareCodec[],
  h264Level: number,
  handlers: WatchHandlers,
): Promise<WatchHandle> {
  try {
    return await subscribeOnce(sharer, track, want, decoders, h264Level, handlers);
  } catch (error) {
    if (commandErrorCode(error) !== "screen_share_no_frames_channel") throw error;
    closeScreenShareFrames();
    return subscribeOnce(sharer, track, want, decoders, h264Level, handlers);
  }
}

async function subscribeOnce(
  sharer: StreamPeer,
  track: MediaTrack,
  want: WatchWant,
  decoders: readonly ScreenShareCodec[],
  h264Level: number,
  handlers: WatchHandlers,
): Promise<WatchHandle> {
  const peer = parsePeer({ ...sharer }, "sharer");
  assertClosedValue(track, MEDIA_TRACKS, "track");
  const asked = wantArgument({ ...want });
  assertSafeCount(h264Level, "H.264 level", 255);
  for (const codec of decoders) assertClosedValue(codec, SCREEN_SHARE_CODECS, "decoder");
  await ensureFramesChannel();
  const subscription = parseSubscription(
    await invoke<unknown>("screen_share_subscribe", {
      sharer: peer,
      track,
      want: asked,
      decoders: [...decoders],
      h264Level,
    }),
  );
  const entry: Subscription = {
    handlers,
    gate: eventGate<ViewerEvent | ViewerFrame>((event) => {
      if ("message" in event) {
        handlers.onFrame(event);
        return;
      }
      switch (event.type) {
        case "info":
          handlers.onInfo(event.info);
          return;
        case "notice":
          handlers.onNotice(event.notice);
          return;
        case "serving":
          handlers.onServing?.({ generation: event.generation, encoding: event.encoding,
            reason: event.reason });
          return;
        case "draw":
          handlers.onDraw?.(event.status, event.color);
          return;
        case "stroke":
          handlers.onStroke?.(event.stroke);
          return;
        case "control":
          handlers.onControl?.(event.status, event.controller, event.allowShortcuts);
          return;
        case "ended":
          entry.over = true;
          subscriptions.delete(subscription);
          heldMessages.delete(subscription);
          retireSubscription(subscription);
          handlers.onEnded(event.reason);
      }
    }),
    over: false,
    delivered: 0,
    acknowledgedDelivered: 0,
    queued: null,
    decoded: null,
    acknowledgedDecoded: 0,
  };
  retiredSubscriptions.delete(subscription);
  subscriptions.set(subscription, entry);
  afterCaller(() => {
    entry.gate.open();
    for (const held of heldMessages.get(subscription) ?? []) dispatchMessage(held);
    heldMessages.delete(subscription);
  });
  const ifOver = ignoreRefusals(["screen_share_not_watching", "screen_share_not_in_call"]);
  return {
    sharer: peer,
    track,
    subscription,
    async setWant(next) {
      await invoke<unknown>("screen_share_set_subscription", {
        subscription,
        want: wantArgument({ ...next }),
      }).catch(ifOver);
    },
    async requestKeyframe() {
      await invoke<unknown>("screen_share_request_keyframe", { subscription }).catch(ifOver);
    },
    async requestDraw() {
      await invoke<unknown>("screen_share_request_draw", { subscription }).catch(ifOver);
    },
    sendStroke(batch) {
      if (entry.over) return;
      void invoke<unknown>("screen_share_send_stroke", {
        subscription,
        stroke: { stroke: batch.stroke, width: batch.width, end: batch.end, points: [...batch.points] },
      }).catch(() => undefined);
    },
    async requestControl() {
      await invoke<unknown>("screen_share_request_control", { subscription }).catch(ifOver);
    },
    sendControlInput(events) {
      if (entry.over || events.length === 0) return;
      void invoke<unknown>("screen_share_send_control_input", {
        subscription,
        events: events.map((item) => ({
          kind: item.kind,
          modifiers: item.modifiers,
          x: Math.trunc(item.x),
          y: Math.trunc(item.y),
          code: Math.trunc(item.code),
          text: item.text,
        })),
      }).catch(() => undefined);
    },
    async releaseControl() {
      await invoke<unknown>("screen_share_release_control", { subscription }).catch(ifOver);
    },
    async status() {
      return invoke<unknown>("screen_share_subscription_status", { subscription }).then(parseStatus);
    },
    reportDecoder(queuedFrames, decodedFrames) {
      entry.queued = Math.min(Math.max(Math.trunc(queuedFrames), 0), 65_535);
      if (decodedFrames !== undefined) {
        entry.decoded = Math.min(Math.max(Math.trunc(decodedFrames), 0), Number.MAX_SAFE_INTEGER);
      }
    },
    async stop() {
      entry.over = true;
      entry.gate.discard();
      subscriptions.delete(subscription);
      heldMessages.delete(subscription);
      retireSubscription(subscription);
      await invoke<unknown>("screen_share_unsubscribe", { subscription }).catch(ifOver);
    },
  };
}
