import { BridgeValidationError } from "./commandErrors";
// Screen sharing (T13, SS3; `docs/design/screen-share.md`). Mirrors the seventeen `screen_share_*`
// Tauri commands registered from `src-tauri/src/screen_share_commands.rs`, whose state methods and
// DTOs live in `src-tauri/src/state/screen_share.rs` and `screen_share/dto.rs`, the four macOS ones
// of `src-tauri/src/screen_share_native_commands.rs` (SS8), and the `screen-share-changed` event
// that module sends. In short:
//   - On Windows and Linux the webview captures and encodes (`getDisplayMedia`, WebCodecs); on
//     macOS Rust does both natively (`ScreenShareSettings.capture`). Rust seals, sends, relays and
//     opens the frames. A device goes live in the call it is in -- a Space voice channel or a DM
//     call -- and its peers in that call watch. `getScreenShareState` and the event carry what is
//     live in the call; `getScreenShareStreamers` tells who is live in any voice channel a reader
//     can see (the LIVE badge).
//   - `startScreenShare` opens a channel for the share's events (`onTargets`,
//     `onKeyframeWanted`, ...) and returns a `ShareHandle`; `handle.pushFrame` sends one frame
//     message (`screenShareFrame.ts`) as the raw body of an invoke, or as one base64 string in
//     `frame` on Android, whose webview has no raw body. Push frames one at a time, in order; the
//     answer is at once.
//   - `watchScreenShare` opens a channel for a stream: its info and notices as events, each frame
//     as a `ViewerFrame` whose payload sits in the message's own buffer, ready to transfer to a
//     decoder without a copy. The bridge counts the frames it received back to Rust, which holds
//     frames back while too many are on their way; a decoder that cannot keep up asks
//     `requestKeyframe`.
//   - A handle's handlers are called only after the promise that returned the handle resolved,
//     from a microtask after the awaiting code ran, and never after the share or watch ended. A
//     malformed event or frame is dropped, never handed on.
//   - The webview may capture only while a click armed it: `armScreenCapture` right before
//     `getDisplayMedia`, `disarmScreenCapture` once that call settled.
//   - A native share (`startNativeScreenShare`) opens the system's picker in Rust and needs no
//     frames from the page; its handle changes the source and the quality. A capture refused for
//     the Screen Recording permission is `screen_share_capture_denied`, and
//     `openScreenRecordingSettings` opens the place to allow it. A native capture that stops on its
//     own -- a closed window, the system's "Stop sharing" -- says so first (`onCaptureEnded`).
//     `cancelNativeScreenSharePick` closes an open picker as cancelled: a Stop while it is open.
//   - A share's sound (SS7) is Rust's own: `stream.audio` in the share's settings turns the
//     capture of what the system plays, less Hub's own sound, on and off, where the platform can
//     (`ScreenShareSettings.streamAudio`, Windows and macOS 14.2+). A viewer hears it in its voice mix at
//     the stream volume (`setScreenShareStreamVolume`), which no person's volume touches.
//   - Locking the app, leaving the call, a Listen standing and the like end a share or a watch
//     from the Rust side, with the reason in the `ended` event.

import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { commandErrorCode } from "./backend";
import { encodeBase64 } from "./base64";
import { readFrameMessage, SCREEN_SHARE_CODECS, type ScreenShareCodec } from "./screenShareFrame";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  assertSafeCount,
  assertVoiceJoinId,
  exactKeys,
  record,
} from "./scopedValidation";

export { SCREEN_SHARE_CODECS, type ScreenShareCodec } from "./screenShareFrame";

export const SCREEN_SHARE_CHANGED_EVENT = "screen-share-changed";

/**
 * The refusals the screen share commands name (`ScreenShareErrorKind` in `state/screen_share.rs`),
 * beside `app_locked` (a locked app starts no share and no watch), `invalid_account_id` and
 * `invalid_device_id` (a malformed peer), and `scoped_invalid_input` (a malformed Space or channel
 * id).
 */
export const SCREEN_SHARE_ERROR_CODES = [
  "screen_share_not_in_call",
  "screen_share_no_speak_standing",
  "screen_share_already_live",
  "screen_share_not_live",
  "screen_share_already_watching",
  "screen_share_not_watching",
  "screen_share_sharer_unreachable",
  "screen_share_blocked",
  "screen_share_own_stream",
  "screen_share_invalid_settings",
  "screen_share_invalid_frame",
  "screen_share_invalid_media_report",
  "screen_share_settings_unavailable",
  "screen_share_sound_unavailable",
  "screen_share_capture_unavailable",
  "screen_share_capture_cancelled",
  "screen_share_capture_denied",
  "screen_share_capture_failed",
] as const;

/** The size presets, smallest first; "source" is the display's own size, up to 1440p. */
export const SHARE_RESOLUTIONS = ["p720", "p1080", "p1440", "source"] as const;
export type ShareResolution = (typeof SHARE_RESOLUTIONS)[number];

export const SHARE_FRAME_RATES = [15, 30, 60] as const;
export type ShareFrameRate = (typeof SHARE_FRAME_RATES)[number];

/** What the sharer is told when the share lowers its quality. */
export const SHARE_NOTICES = ["slow_upload", "relay_budget"] as const;
export type ShareNotice = (typeof SHARE_NOTICES)[number];

/** Why a share ended. */
export const SHARE_END_REASONS = ["stopped", "listen_standing", "call_left", "app_locked"] as const;
export type ShareEndReason = (typeof SHARE_END_REASONS)[number];

/** Why a native capture stopped on its own: the system's "Stop", a closed window, a failure. */
export const CAPTURE_END_REASONS = ["stopped", "source_closed", "failed"] as const;
export type CaptureEndReason = (typeof CAPTURE_END_REASONS)[number];

/** How this device captures the screen: in the webview, natively in Rust (macOS), or not at all. */
export const SCREEN_SHARE_CAPTURE_KINDS = ["webview", "native", "none"] as const;
export type ScreenShareCaptureKind = (typeof SCREEN_SHARE_CAPTURE_KINDS)[number];

/** What a share shows: a screen or window, or (a DM call's) camera. */
export const STREAM_SOURCES = ["screen", "camera"] as const;
export type StreamSource = (typeof STREAM_SOURCES)[number];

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
 * it now, or the chain it belongs to is broken -- so the encoder's next frame should be a keyframe,
 * and the frames before it are of no use. `stale`: no share of this number is live any more; stop
 * encoding.
 */
export type PushOutcome = (typeof PUSH_OUTCOMES)[number];

/** A participant device of the call. */
export interface StreamPeer {
  accountId: string;
  deviceId: string;
}

/** The stream a peer announced. */
export interface StreamInfo {
  /** The share's number: a random 64-bit value, as decimal text. */
  generation: string;
  codec: ScreenShareCodec;
  width: number;
  height: number;
  fps: number;
  audio: boolean;
  source: StreamSource;
}

export interface ShareQuality {
  resolution: ShareResolution;
  frameRate: ShareFrameRate;
}

/** What the encoder produces. */
export interface StreamSettings {
  codec: ScreenShareCodec;
  width: number;
  height: number;
  fps: number;
  audio: boolean;
  source: StreamSource;
}

/**
 * The encoder a share runs on, for the log (test 0.0.1 #47): its WebCodecs codec string, whether
 * it was asked to run in hardware (a choice the probe made only where the webview has one), and
 * whether it makes two temporal layers.
 */
export interface EncoderReport {
  codecString: string;
  hardware: boolean;
  temporalLayers: boolean;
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
  /** The bitrate the preset aims for, in bits a second. */
  targetBps: number;
  /** How many viewers this device's upload feeds directly at it. */
  directViewers: number;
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
  /** The webview may send its camera in a DM call (Windows, Android); `false` hides "Camera". */
  camera: boolean;
}

/** One viewer of this device's share, and where the relay tree placed it. */
export interface LiveViewer {
  peer: StreamPeer;
  /** The relaying viewer that feeds it, `null` for this device itself. */
  parent: StreamPeer | null;
  /** Hops from this device. */
  depth: number;
}

/** This device's share, as its sharer sees it. */
export interface LiveShare {
  generation: string;
  quality: ShareQuality;
  stream: StreamSettings;
  viewers: LiveViewer[];
}

/** A peer of the call that announced it is live. */
export interface AnnouncedStream {
  sharer: StreamPeer;
  info: StreamInfo;
}

/** Screen sharing in this device's call now. */
export interface ScreenShareState {
  live: LiveShare | null;
  watching: StreamPeer | null;
  /** The call's peers that announced they are live. */
  streams: AnnouncedStream[];
}

/** What the encoder aims for now. */
export interface EncoderTargets {
  bitrateBps: number;
  fps: number;
  resolution: ShareResolution;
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

function parseStreamInfo(value: unknown, context: string): StreamInfo {
  const info = record(value, context);
  exactKeys(info, ["generation", "codec", "width", "height", "fps", "audio", "source"], context);
  assertGeneration(info.generation, `${context} generation`);
  assertClosedValue(info.codec, SCREEN_SHARE_CODECS, `${context} codec`);
  assertRange(info.width, 1, MAX_DIMENSION, `${context} width`);
  assertRange(info.height, 1, MAX_DIMENSION, `${context} height`);
  assertRange(info.fps, 1, MAX_FPS, `${context} fps`);
  assertBoolean(info.audio, `${context} audio`);
  assertClosedValue(info.source, STREAM_SOURCES, `${context} source`);
  return {
    generation: info.generation,
    codec: info.codec,
    width: info.width,
    height: info.height,
    fps: info.fps,
    audio: info.audio,
    source: info.source,
  };
}

function parseFrameRate(value: unknown, context: string): ShareFrameRate {
  if (!(SHARE_FRAME_RATES as readonly unknown[]).includes(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value as ShareFrameRate;
}

function parseQuality(value: unknown, context: string): ShareQuality {
  const quality = record(value, context);
  exactKeys(quality, ["resolution", "frameRate"], context);
  assertClosedValue(quality.resolution, SHARE_RESOLUTIONS, `${context} resolution`);
  return {
    resolution: quality.resolution,
    frameRate: parseFrameRate(quality.frameRate, `${context} frameRate`),
  };
}

function parseStreamSettings(value: unknown, context: string): StreamSettings {
  const stream = record(value, context);
  exactKeys(stream, ["codec", "width", "height", "fps", "audio", "source"], context);
  assertClosedValue(stream.codec, SCREEN_SHARE_CODECS, `${context} codec`);
  assertRange(stream.width, 1, MAX_DIMENSION, `${context} width`);
  assertRange(stream.height, 1, MAX_DIMENSION, `${context} height`);
  assertRange(stream.fps, 1, MAX_FPS, `${context} fps`);
  assertBoolean(stream.audio, `${context} audio`);
  assertClosedValue(stream.source, STREAM_SOURCES, `${context} source`);
  return {
    codec: stream.codec,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    audio: stream.audio,
    source: stream.source,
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
    ["resolution", "frameRate", "maxWidth", "maxHeight", "targetBps", "directViewers"],
    "Screen share preset",
  );
  assertClosedValue(preset.resolution, SHARE_RESOLUTIONS, "Screen share preset resolution");
  assertRange(preset.maxWidth, 1, MAX_DIMENSION, "Screen share preset maxWidth");
  assertRange(preset.maxHeight, 1, MAX_DIMENSION, "Screen share preset maxHeight");
  assertSafeCount(preset.targetBps, "Screen share preset targetBps");
  assertSafeCount(preset.directViewers, "Screen share preset directViewers", 255);
  return {
    resolution: preset.resolution,
    frameRate: parseFrameRate(preset.frameRate, "Screen share preset frameRate"),
    maxWidth: preset.maxWidth,
    maxHeight: preset.maxHeight,
    targetBps: preset.targetBps,
    directViewers: preset.directViewers,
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
      "camera",
    ],
    "Screen share settings",
  );
  assertBoolean(settings.helpRelay, "Screen share settings helpRelay");
  assertBoolean(settings.privacyMode, "Screen share settings privacyMode");
  assertSafeCount(settings.uploadEstimateBps, "Screen share settings uploadEstimateBps");
  assertClosedValue(settings.capture, SCREEN_SHARE_CAPTURE_KINDS, "Screen share settings capture");
  assertBoolean(settings.streamAudio, "Screen share settings streamAudio");
  assertBoolean(settings.camera, "Screen share settings camera");
  return {
    helpRelay: settings.helpRelay,
    privacyMode: settings.privacyMode,
    uploadEstimateBps: settings.uploadEstimateBps,
    capture: settings.capture,
    streamAudio: settings.streamAudio,
    streamVolume: parseStreamVolume(settings.streamVolume),
    presets: array(settings.presets, "Screen share settings presets").map(parsePreset),
    camera: settings.camera,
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
  exactKeys(live, ["generation", "quality", "stream", "viewers"], "Live share");
  assertGeneration(live.generation, "Live share generation");
  return {
    generation: live.generation,
    quality: parseQuality(live.quality, "Live share quality"),
    stream: parseStreamSettings(live.stream, "Live share stream"),
    viewers: array(live.viewers, "Live share viewers").map(parseLiveViewer),
  };
}

function parseAnnouncedStream(value: unknown): AnnouncedStream {
  const stream = record(value, "Announced stream");
  exactKeys(stream, ["sharer", "info"], "Announced stream");
  return {
    sharer: parsePeer(stream.sharer, "Announced stream sharer"),
    info: parseStreamInfo(stream.info, "Announced stream info"),
  };
}

export function parseScreenShareState(value: unknown): ScreenShareState {
  const state = record(value, "Screen share state");
  exactKeys(state, ["live", "watching", "streams"], "Screen share state");
  return {
    live: state.live === null ? null : parseLiveShare(state.live),
    watching: state.watching === null ? null : parsePeer(state.watching, "Screen share watching"),
    streams: array(state.streams, "Screen share streams").map(parseAnnouncedStream),
  };
}

// -- Events of a share and of a watch --

/** What a share tells its sharer. */
export type SharerEvent =
  | ({ type: "targets" } & EncoderTargets)
  | { type: "keyframe_wanted" }
  | { type: "notice"; notice: ShareNotice }
  | { type: "viewers"; viewers: StreamPeer[] }
  | { type: "capture_ended"; reason: CaptureEndReason }
  | { type: "sound_blocked" }
  | { type: "ended"; reason: ShareEndReason };

/** The event a share's channel carried, or `null` when it is malformed. */
export function parseSharerEvent(value: unknown): SharerEvent | null {
  try {
    const event = record(value, "Sharer event");
    switch (event.type) {
      case "targets":
        exactKeys(event, ["type", "bitrateBps", "fps", "resolution"], "Sharer event");
        assertSafeCount(event.bitrateBps, "Sharer event bitrateBps", 4_294_967_295);
        assertRange(event.fps, 1, MAX_FPS, "Sharer event fps");
        assertClosedValue(event.resolution, SHARE_RESOLUTIONS, "Sharer event resolution");
        return {
          type: "targets",
          bitrateBps: event.bitrateBps,
          fps: event.fps,
          resolution: event.resolution,
        };
      case "keyframe_wanted":
        exactKeys(event, ["type"], "Sharer event");
        return { type: "keyframe_wanted" };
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

/** What a watch tells its viewer, besides the frames. */
export type ViewerEvent =
  | { type: "info"; info: StreamInfo }
  | { type: "notice"; notice: ViewerNotice }
  | { type: "ended"; reason: WatchEndReason };

/** The event a watch's channel carried, or `null` when it is malformed. */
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
 * share or a watch only once it holds its handle. `discard` drops what is held and what follows.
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
 * Stops a share and a watch that Rust still holds although no session of this page does: the
 * page was reloaded, so nobody encodes the share's frames or shows the stream. Ask once, as the
 * page starts. Where nothing is held it does nothing.
 */
export async function stopOrphanedScreenShares(): Promise<void> {
  const state = await getScreenShareState();
  const gone = ["screen_share_not_live", "screen_share_not_watching", "screen_share_not_in_call"];
  const ignoreGone = ignoreRefusals(gone);
  if (state.live !== null) await invoke<unknown>("screen_share_stop").catch(ignoreGone);
  await invoke<unknown>("screen_share_stop_watches").catch(ignoreGone);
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
  /** What to encode at now: the share sends it at the start and at every change. */
  onTargets(targets: EncoderTargets): void;
  /** Encode the next frame as a keyframe. */
  onKeyframeWanted(): void;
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
  /** The share is over, whichever way; no other handler is called after it. */
  onEnded(reason: ShareEndReason): void;
}

export interface ShareHandle {
  /** The share's number, as decimal text (`BigInt(handle.generation)` for a frame header). */
  readonly generation: string;
  /** Hands the share one frame message (`screenShareFrame.ts`) and says what became of it. */
  pushFrame(message: ArrayBuffer): Promise<PushOutcome>;
  /**
   * The quality, or what the encoder produces, changed -- a new source, size or frame rate -- or
   * the sound was turned on or off (`stream.audio`).
   */
  update(settings: ShareSettings): Promise<void>;
  /** Stops the share; a share that is over already is no error. */
  stop(): Promise<void>;
}

function dispatchSharerEvent(event: SharerEvent, handlers: SharerHandlers): void {
  switch (event.type) {
    case "targets":
      handlers.onTargets({
        bitrateBps: event.bitrateBps,
        fps: event.fps,
        resolution: event.resolution,
      });
      return;
    case "keyframe_wanted":
      handlers.onKeyframeWanted();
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

/** Stops the share; a share that is over already is no error. */
async function stopShare(): Promise<void> {
  await invoke<unknown>("screen_share_stop").catch(
    ignoreRefusals(["screen_share_not_live", "screen_share_not_in_call"]),
  );
}

/**
 * Goes live in the call this device is in. The first event is the targets to encode at. Refused
 * with `screen_share_not_in_call`, `screen_share_no_speak_standing`, `screen_share_already_live`,
 * `screen_share_sound_unavailable` (sound asked for where it cannot be captured) or `app_locked`.
 */
export async function startScreenShare(
  settings: ShareSettings,
  handlers: SharerHandlers,
  encoder: EncoderReport,
): Promise<ShareHandle> {
  const argument = shareSettingsArgument(settings);
  const channel = sharerChannel(handlers);
  let generation: string;
  try {
    generation = parseStarted(
      await invoke<unknown>("screen_share_start",
        { settings: argument, events: channel.events, encoder }),
    );
  } catch (error) {
    channel.refused();
    throw error;
  }
  channel.opened();
  return {
    generation,
    async pushFrame(message) {
      if (channel.isOver()) return "stale";
      const outcome = await invoke<unknown>(
        "screen_share_push_frame",
        isAndroidRuntime() ? { frame: encodeBase64(new Uint8Array(message)) } : message,
      );
      assertClosedValue(outcome, PUSH_OUTCOMES, "Screen share push outcome");
      return outcome;
    },
    async update(next) {
      await invoke<unknown>("screen_share_update", { settings: shareSettingsArgument(next) });
    },
    stop: stopShare,
  };
}

// -- Sharing natively (macOS) --

/** What a native share captures: the Go Live modal's choice. */
export interface NativeShareRequest {
  surface: "monitor" | "window";
  quality: ShareQuality;
  /** Include the sound the system plays, without Hub's own. */
  sound: boolean;
}

export interface NativeShareHandle {
  /** The share's number, as decimal text. */
  readonly generation: string;
  /**
   * Shows the system's picker again; the stream goes on with what is picked. Refused with
   * `screen_share_capture_cancelled` when the picker is closed, which changes nothing.
   */
  changeSource(): Promise<void>;
  /** A new quality, or the sound turned on or off: the capture starts over with it. */
  update(change: { quality: ShareQuality; sound: boolean }): Promise<void>;
  /** Stops the share and its capture; a share that is over already is no error. */
  stop(): Promise<void>;
}

const SURFACES = ["monitor", "window"] as const;

/**
 * Shows the system's picker for a screen or a window and goes live in the call this device is in
 * with what is picked; Rust captures and encodes it. The first event is the targets. Refused with
 * `screen_share_capture_cancelled` (the picker was closed), `screen_share_capture_denied` (Screen
 * Recording is not allowed), `screen_share_capture_failed`, `screen_share_capture_unavailable`,
 * and as `startScreenShare` is.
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
    async changeSource() {
      await invoke<unknown>("screen_share_change_source_native");
    },
    async update(change) {
      assertBoolean(change.sound, "sound");
      const quality = parseQuality({ ...change.quality }, "Share quality");
      await invoke<unknown>("screen_share_update_native", {
        request: { quality, sound: change.sound },
      });
    },
    stop: stopShare,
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

/** One frame of a watched stream, in order, whole and checked. */
export interface ViewerFrame {
  keyframe: boolean;
  codec: ScreenShareCodec;
  /** The share's number, as the frame header carries it. */
  generation: bigint;
  /** The wire sequence: grows by one for a frame after a frame, jumps where frames were skipped. */
  sequence: number;
  timestampUs: number;
  /** The whole frame message: transfer it to the decoder. The frame starts at `payloadOffset`. */
  message: ArrayBuffer;
  payloadOffset: number;
}

export interface WatchHandlers {
  /** The stream this watch gets: at the start and at every change. */
  onInfo(info: StreamInfo): void;
  onFrame(frame: ViewerFrame): void;
  onNotice(notice: ViewerNotice): void;
  /** The watch is over, whichever way; no other handler is called after it. */
  onEnded(reason: WatchEndReason): void;
}

export interface WatchHandle {
  readonly sharer: StreamPeer;
  /** The stage is hidden (`false`) or shown again: the video pauses, or resumes at a keyframe. */
  setVideo(video: boolean): Promise<void>;
  /** The decoder needs a keyframe. */
  requestKeyframe(): Promise<void>;
  /** How many frames wait in the decoder now; the share sends it on in its reports. */
  reportDecoderQueue(frames: number): void;
  /** Stops watching. Nothing is delivered afterwards; a watch that is over already is no error. */
  stop(): Promise<void>;
}

/** After how many received frames the bridge tells Rust the count. */
export const ACK_EVERY_FRAMES = 8;

/**
 * Watches `sharer`'s stream in its own channel: the one screen, or one of a call's cameras.
 * `decoders` lists the codecs this device decodes; a sharer whose codec is not among them refuses
 * the watch. Refused with
 * `screen_share_not_in_call`, `screen_share_already_watching`, `screen_share_sharer_unreachable`,
 * `screen_share_blocked`, `screen_share_own_stream` or `app_locked`.
 */
export async function watchScreenShare(
  sharer: StreamPeer,
  decoders: readonly ScreenShareCodec[],
  handlers: WatchHandlers,
  camera = false,
): Promise<WatchHandle> {
  const peer = parsePeer({ ...sharer }, "sharer");
  for (const codec of decoders) assertClosedValue(codec, SCREEN_SHARE_CODECS, "decoder");
  let over = false;
  const gate = eventGate<ViewerEvent | ViewerFrame>((event) => {
    if (over) return;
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
      case "ended":
        over = true;
        handlers.onEnded(event.reason);
    }
  });
  const frames = new Channel<unknown>();
  let received = 0;
  let acknowledged = 0;
  frames.onmessage = (message) => {
    if (over) return;
    if (!isArrayBuffer(message)) {
      const event = parseViewerEvent(message);
      if (event !== null) gate.push(event);
      return;
    }
    received += 1;
    if (received - acknowledged >= ACK_EVERY_FRAMES) {
      acknowledged = received;
      void invoke<unknown>("screen_share_ack_frames", { channel: frames.id, received }).catch(
        () => undefined,
      );
    }
    const frame = readFrameMessage(message);
    if (frame !== null) {
      gate.push({ ...frame.header, message, payloadOffset: frame.payloadOffset });
    }
  };
  try {
    await invoke<unknown>("screen_share_watch", {
      sharer: peer,
      decoders: [...decoders],
      frames,
      camera,
    });
  } catch (error) {
    gate.discard();
    frames.onmessage = () => undefined;
    throw error;
  }
  afterCaller(gate.open);
  const ifOver = ignoreRefusals(["screen_share_not_watching", "screen_share_not_in_call"]);
  return {
    sharer: peer,
    async setVideo(video) {
      assertBoolean(video, "video");
      await invoke<unknown>("screen_share_watch_video", { video, channel: frames.id })
        .catch(ifOver);
    },
    async requestKeyframe() {
      await invoke<unknown>("screen_share_request_keyframe", { channel: frames.id }).catch(ifOver);
    },
    reportDecoderQueue(queued) {
      const count = Math.min(Math.max(Math.trunc(queued), 0), 65_535);
      void invoke<unknown>("screen_share_report_decoder", { frames: count, channel: frames.id })
        .catch(() => undefined);
    },
    async stop() {
      over = true;
      gate.discard();
      frames.onmessage = () => undefined;
      await invoke<unknown>("screen_share_unwatch", { channel: frames.id }).catch(ifOver);
    },
  };
}

/** Select bounded camera links before their stream info arrives in a forwarded voice call. */
export async function prepareCameraWatches(
  joinId: string, peers: readonly StreamPeer[],
): Promise<void> {
  assertVoiceJoinId(joinId);
  const checked = peers.map(peer => parsePeer(peer, "Camera peer"));
  await invoke("screen_share_prepare_cameras", { joinId, peers: checked });
}
