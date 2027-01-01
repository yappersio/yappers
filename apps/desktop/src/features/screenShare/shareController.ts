// The publisher of one media track (M5; design 4.1, 4.11): the screen's or the camera's own
// controller, for the Go Live modal and the live panel (SS6) to drive and to show.
//
//   const result = await publisher.start({ surface: "monitor", quality, capabilities });
//   publisher.subscribe(listener); publisher.getState()  // for `useSyncExternalStore`
//   await publisher.changeSource(); await publisher.setQuality(next);
//   await publisher.setSound(false); await publisher.stop();
//
// A publisher is built from one capture strategy (`screenCapture.ts`, `cameraCapture.ts`): a
// screen publisher never sees a camera and the reverse. Each publisher keeps its own phase, busy
// flag, encode client, pipeline, preview and stats; starting, stopping or failing one never
// touches the other.
//
// `start` opens the capture (`getDisplayMedia` for a screen, `getUserMedia` for a camera and for
// a video device streamed as the screen track, such as OBS Virtual Camera), goes
// live in the call through the bridge, and runs the whole chain: the capture track's frames go to
// the encode worker (`encodeRuntime.ts`), each encoded frame is pushed to the share
// (`pushPipeline.ts`, `bridge/screenShareBridge.ts`), and what the share tells its sharer is
// applied -- the targets to encode at, a keyframe to make. The share ends when the user stops it,
// the shared window or screen goes away (`source_closed`), the encoder fails (`encoder_failed`),
// or the backend ends it: the call ended, the standing fell to Listen, the app locked.
//
//   - Every action is one at a time. While a picker is open, a start is under way, or a change of
//     source or quality is in flight, another `start`, `changeSource` or `setQuality` answers
//     `busy` and opens no second picker.
//   - A picker that is cancelled is no error: `start` answers `cancelled` and changes nothing,
//     and a live share goes on when the picker of `changeSource` is cancelled.
//   - `changeSource` opens the picker again (a camera flips); the stream goes on and the next
//     frame from the new source is a keyframe. `setQuality` reconfigures the encoder and viewers
//     get a keyframe. The codec of a session does not change.
//   - The share's sound (SS7) is captured by the host, not the page: `start` asks for it with
//     `sound` where the host said it can (`soundAvailable`), and `setSound` turns it on or off
//     while live. Where sound cannot be captured, `setSound` answers `unsupported`.
//   - The local preview is `state.preview`, the captured stream itself and never decoded.
//   - `state.ended` says why the last share ended until the next start or `dismissEnded()`.
//   - A frame the share cannot take, or turns back, breaks the chain a viewer decodes: frames are
//     dropped up to the next keyframe, which the encoder is asked for. The capture never waits
//     for a push.

import { commandErrorCode } from "../../bridge/backend";
import {
  armScreenCapture,
  disarmScreenCapture,
  reportMediaError,
  reportMediaStats,
  reportPageMediaError,
  startPublication,
  type EncoderTargets,
  type EncoderReport,
  type MediaStats,
  type ShareBestFor,
  type ShareQuality,
  type ShareEndReason,
  type ShareHandle,
  type ShareNotice,
  type ShareSettings,
  type SharerHandlers,
  type ShareResolution,
  type ScreenSharePreset,
  type MediaTrack,
  type StreamPeer,
} from "../../bridge/screenShareBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { cameraCapture } from "./cameraCapture";
import { cameraFrames, cameraFramesHideRotation, selectCameraFramePath, type CameraFramePath } from "./cameraFrames";
import {
  CAMERA_SMALL_SIZE,
  presetOf,
  presetsFor,
  type ShareSource,
  type CameraEncodingPlan,
  type PresetCapability,
  type ScreenShareCapabilities,
} from "./capabilityProbe";
import { dualEncoderSupport, type DualEncoderPlan } from "./dualEncoderProbe";
import {
  createEncodeClient,
  type EncodeClient,
  type EncodeFrameInput,
  type EncodeHandlers,
} from "./encodeClient";
import type { EncodeEncoding } from "./encodeRuntime";
import {
  createNativeShareController,
  createRoutedShareController,
  nativeShareDependencies,
} from "./nativeShareController";
import { createPushPipeline, emptyPushStats, type PushPipeline } from "./pushPipeline";
import {
  addPublishStats,
  createPublishStatsWindow,
  publishStatsOf,
  type PublishStats,
  type PublishStatsWindow,
} from "./publishStats";
import type { EncoderChoice, Size } from "./screenSharePresets";
import { screenCapture, insideCap } from "./screenCapture";
import { screenShareDraw } from "./shareDraw";
import { screenShareControl } from "./shareControl";
import type { OverlayTarget } from "../../bridge/screenShareBridge";

/** What a display capture shares, for the sharer's draw overlay. */
function overlayTargetOf(captured: MediaStreamTrack): OverlayTarget {
  const settings = captured.getSettings() as MediaTrackSettings & { displaySurface?: string };
  const surface = settings.displaySurface === "monitor" ? "monitor"
    : settings.displaySurface === "window" || settings.displaySurface === "browser" ? "window"
      : "unknown";
  return { surface, width: settings.width ?? 0, height: settings.height ?? 0, native: false };
}

/** What the screen track streams: a display, one window, or a video device (a camera, OBS). */
export type ShareSurface = "monitor" | "window" | "device";

/** The state's own word for what a publisher sends: a screen surface, or the camera. */
export type PublisherSurface = ShareSurface | "camera";

/** Whose presets a surface streams at: a video device's, or the screen's. */
function sourceOf(surface: PublisherSurface): ShareSource {
  return surface === "device" ? "device" : "screen";
}

/** Which camera a camera publisher sends: the front one, or the back one. */
export type CameraFacing = "user" | "environment";

/** The screen's "Best for" choice (design 4.6): motion or text. */
export type BestFor = ShareBestFor;

export type SharePhase = "idle" | "picking" | "starting" | "live" | "stopping";

/**
 * Why a share ended besides the reasons the backend gives; `capture_failed` is a native capture's
 * (macOS) own failure.
 */
export type ShareEndedReason =
  | ShareEndReason
  | "source_closed"
  | "encoder_failed"
  | "capture_failed";

export interface ShareEncoding {
  codec: EncoderChoice["codec"];
  /** The size and frame rate the encoder produces now, and the bitrate it aims for. */
  width: number;
  height: number;
  fps: number;
  bitrateBps: number;
  hardware: boolean;
}

export interface ShareControllerState {
  phase: SharePhase;
  surface: PublisherSurface | null;
  quality: ShareQuality | null;
  /** The share's number, as decimal text, once it is live. */
  generation: string | null;
  encoding: ShareEncoding | null;
  /** Everyone who watches now, relayed viewers included. */
  viewers: StreamPeer[];
  /** The last notice, numbered: the share's own, or `sound_blocked` from a native capture. */
  notice: { kind: ShareNotice | "sound_blocked"; seq: number } | null;
  /** Why the last share ended, `null` after a stop by the user. */
  ended: { reason: ShareEndedReason } | null;
  /** A change of source, quality or sound is in flight. */
  changing: boolean;
  /** The captured stream, for the local preview. */
  preview: MediaStream | null;
  /** Active native capture only. The system picker can supply metadata alone. */
  nativePreview?: "sample" | "source" | null;
  /** A successful source switch changes the picture within one publication. */
  sourceRevision?: number;
  /** The share carries the sound the system plays. */
  sound: boolean;
  /** The host can capture the system's sound: the sound can be turned on and off. */
  soundAvailable: boolean;
  /** The camera a camera publisher sends, `null` for a screen. */
  facing: CameraFacing | null;
  /** The screen's "Best for" choice; `null` for a camera and for a native capture until asked. */
  bestFor?: BestFor | null;
  /** The last 10 s window's numbers, one per encoding; empty until the first window closes. */
  stats?: PublishStats[];
}

export interface StartRequest {
  /** The screen's source kind; a camera needs none. */
  surface?: ShareSurface;
  /** The video device a `device` surface opens (`MediaDeviceInfo.deviceId`). */
  deviceId?: string;
  /** The screen's quality; a camera's shape comes from the host's table. */
  quality?: ShareQuality;
  capabilities: ScreenShareCapabilities;
  /** Smooth motion or sharp text: a screen's own choice. */
  bestFor?: BestFor;
  /** Lifetime of the call that requested automatic camera capture. */
  current?: () => boolean;
  /** Whether the host can capture the system's sound (`ScreenShareSettings.streamAudio`). */
  soundAvailable?: boolean;
  /** Include the sound the system plays; only where `soundAvailable`. */
  sound?: boolean;
  /** A camera in a one-to-one call keeps its large shape; outside one it caps lower. */
  oneToOne?: boolean;
  /** The screen or window chosen in the app's own picker (Windows native capture). */
  sourceId?: string;
}

/** Why an action did not happen. */
export type ShareFailure =
  | { reason: "busy" }
  /** This device cannot share at this quality, or the session's codec cannot take it. */
  | { reason: "unsupported" }
  /** The picker was cancelled, or the share ended meanwhile. It is nothing to report. */
  | { reason: "cancelled" }
  | { reason: "capture_failed"; name: string }
  /** macOS refused the capture: Hub is not allowed to record the screen. */
  | { reason: "capture_denied" }
  | { reason: "backend"; code: string };

export type CaptureFailure = ShareFailure;

export type ShareResult = { ok: true } | ({ ok: false } & ShareFailure);

export interface ShareController {
  getState(): ShareControllerState;
  subscribe(listener: () => void): () => void;
  start(request: StartRequest): Promise<ShareResult>;
  changeSource(): Promise<ShareResult>;
  setQuality(quality: ShareQuality): Promise<ShareResult>;
  /** A screen's "Best for" change: an update, never a restart. */
  setBestFor(bestFor: BestFor): Promise<ShareResult>;
  /** Turns the share's sound on or off; viewers hear of it with the stream's info. */
  setSound(on: boolean): Promise<ShareResult>;
  /** Stops the share, or takes back a start that is under way. */
  stop(): Promise<void>;
  /** Forgets why the last share ended. */
  dismissEnded(): void;
}

/** What the publisher needs of the webview and the bridge, so a test can stand in for them. */
export interface ShareControllerDependencies {
  arm(): Promise<void>;
  disarm(): Promise<void>;
  start(
    settings: ShareSettings,
    handlers: SharerHandlers,
    encoder: EncoderReport,
  ): Promise<ShareHandle>;
  getDisplayMedia(options: DisplayMediaStreamOptions): Promise<MediaStream>;
  getUserMedia(constraints: MediaStreamConstraints): Promise<MediaStream>;
  /** The frames of a capture track, for the encode worker. */
  readFrames(track: MediaStreamTrack, path?: CameraFramePath): ReadableStream<VideoFrame>;
  createEncoder(handlers: EncodeHandlers): EncodeClient;
  errorCode(error: unknown): string;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
  setInterval(callback: () => void, ms: number): number;
  clearInterval(timer: number): void;
  /** The page's clock, in milliseconds. */
  now(): number;
  /** Writes one 10 s lifecycle line; `reportMediaStats` in production. */
  reportStats(stats: MediaStats): Promise<void>;
  /**
   * Whether the bridge and host take a camera's second encoding. The bridge carries `low` and the
   * host records it, so production publishes it when the probe can run two encoders.
   */
  publishesCameraLow?: boolean;
  /** The session's "two encoders run" answer; the first camera start probes it. */
  dualEncoders?(main: DualEncoderPlan, low: DualEncoderPlan): Promise<boolean>;
  /** The camera chosen in Settings (`deviceId`), `null` for the default one. */
  preferredCamera?(): string | null;
  /** The chosen camera is gone and the default one opened instead: tell the person. */
  cameraFallback?(): void;
}

/** What a capture strategy hands the publisher. */
export interface Captured {
  ok: true;
  stream: MediaStream;
  track: MediaStreamTrack;
  /** The size the capture delivers now. */
  size: Size;
  facing: CameraFacing | null;
}

export interface CaptureContext {
  surface: ShareSurface;
  /** The video device of a `device` surface, `null` for any other. */
  deviceId: string | null;
  quality: ShareQuality;
  facing: CameraFacing | null;
  bestFor: BestFor;
}

/**
 * One way of obtaining a track: the screen's picker or the camera. The publisher holds the
 * lifecycle; a strategy only opens, constrains and sizes the capture.
 */
export interface CaptureStrategy {
  readonly track: MediaTrack;
  readonly camera: boolean;
  /** The area the capture is asked for at `preset`; a camera stands it up to the source. */
  cap(preset: PresetCapability, source: Size | null): Size;
  open(request: StartRequest, preset: PresetCapability): Promise<Captured | { ok: false; failure: ShareFailure }>;
  reopen(context: CaptureContext, preset: PresetCapability): Promise<Captured | { ok: false; failure: ShareFailure }>;
  /** Ask the live track for `cap` at `fps`; the size it delivers after. */
  constrain(track: MediaStreamTrack, cap: Size, fps: number): Promise<Size>;
  /** The encoder's size for a delivered `source` inside `cap`. */
  encodeSize(source: Size, cap: Size): Size;
  /** The track's content hint for a "Best for" choice. */
  hint(bestFor: BestFor): "detail" | "motion";
}

/** How long a share whose frames come back stale waits for the backend's own end. */
export const STALE_END_GRACE_MS = 2_000;

const IDLE: ShareControllerState = {
  phase: "idle",
  surface: null,
  quality: null,
  generation: null,
  encoding: null,
  viewers: [],
  notice: null,
  ended: null,
  changing: false,
  preview: null,
  sound: false,
  soundAvailable: false,
  facing: null,
  bestFor: null,
};

/** Everything one share holds while it runs. */
interface Session {
  request: StartRequest;
  surface: PublisherSurface;
  camera: boolean;
  quality: ShareQuality;
  preset: PresetCapability;
  choice: EncoderChoice;
  /** The size preset the encoder works at: the quality's, or one below it. */
  resolution: ShareResolution;
  stream: MediaStream;
  track: MediaStreamTrack;
  /** The size the capture delivers, under the quality's cap. */
  sourceSize: Size;
  /** The cap the main encoding is kept inside (a phone's 360p, or the host's main shape). */
  mainCap: Size;
  /** The camera's low encoding when it is published; `null` for a screen and the fallback. */
  lowPlan: CameraEncodingPlan | null;
  /** The size the encoder produces now. */
  size: Size;
  fps: number;
  bitrateBps: number;
  /** The encoders of this publication: main, and a camera's low one when it produces it. */
  plans: EncodeEncoding[];
  bestFor: BestFor;
  /** The share carries the system's sound. */
  sound: boolean;
  soundAvailable: boolean;
  /** The camera it sends, `null` for a screen. */
  facing: CameraFacing | null;
  /** Where its frames are read: the encode worker, the page, or video callbacks. */
  cameraFrames: CameraFramePath;
  encoder: EncodeClient | null;
  handle: ShareHandle | null;
  /** The share is over: nothing of it is used any more. */
  over: boolean;
  /** An action that needs the session to itself is in flight. */
  busy: boolean;
  /** The encoded frames on their way to the share. */
  pipeline: PushPipeline | null;
  /** The share is not there any more: the backend's own end is awaited until this timer. */
  staleTimer: number | null;
  removeTrackListener: (() => void) | null;
  /** This window's 10 s numbers. */
  statsWindow: PublishStatsWindow;
  statsTimer: number | null;
}

function stopStream(stream: MediaStream): void {
  for (const track of stream.getTracks()) track.stop();
}

function encodingOf(session: Session): ShareEncoding {
  return {
    codec: session.choice.codec,
    width: session.size.width,
    height: session.size.height,
    fps: session.fps,
    bitrateBps: session.bitrateBps,
    hardware: session.choice.hardwareAcceleration === "prefer-hardware",
  };
}

/** `request`'s quality, or the camera's shape at the host's own rate. */
function qualityOf(
  request: StartRequest,
  preset: PresetCapability,
  camera: boolean,
  bestFor: BestFor,
): ShareQuality {
  if (request.quality !== undefined) return { ...request.quality, bestFor };
  return camera
    ? { resolution: "p720", frameRate: preset.frameRate, bestFor: "motion" }
    : { resolution: "p1080", frameRate: preset.frameRate, bestFor };
}
/** The bitrate a preset aims at in the chosen Best for column. */
export function targetBpsFor(preset: ScreenSharePreset, bestFor: BestFor): number {
  return bestFor === "text" ? preset.sharpTextBps : preset.targetBps;
}

/** The probe preset of one of the host's camera encodings at `cap`. */
function cameraPresetAt(plan: CameraEncodingPlan, cap: Size): PresetCapability {
  return {
    resolution: "p720",
    frameRate: plan.encoding.fps as 15 | 30 | 60,
    maxWidth: cap.width,
    maxHeight: cap.height,
    targetBps: plan.encoding.targetBps,
    sharpTextBps: plan.encoding.targetBps,
    directViewers: 0,
    encoder: plan.encoder,
  };
}

/** One camera encoding as the dual-encoder probe asks for it. */
function dualPlanOf(plan: CameraEncodingPlan): DualEncoderPlan {
  return {
    choice: plan.encoder,
    size: { width: plan.encoding.width, height: plan.encoding.height },
    fps: plan.encoding.fps,
    bitrateBps: plan.encoding.targetBps,
  };
}

export function createPublisher(
  track: MediaTrack,
  capture: CaptureStrategy,
  dependencies: ShareControllerDependencies,
): ShareController {
  let state: ShareControllerState = IDLE;
  const listeners = new Set<() => void>();
  let session: Session | null = null;
  /** A start that is under way: the picker is open, or the share is being set up. */
  let attempt: { cancelRequested: boolean } | null = null;
  let noticeSeq = 0;

  const update = (change: Partial<ShareControllerState>) => {
    state = { ...state, ...change };
    for (const listener of [...listeners]) listener();
  };

  const idle = () =>
    update({
      phase: "idle",
      surface: null,
      quality: null,
      bestFor: null,
      changing: false,
    });

  /** Whether `candidate` is the share that runs now. */
  const running = (candidate: Session) => session === candidate && !candidate.over;

  /** The preset's own cap, as the host lists it. */
  const capOf = (candidate: Session, resolution: ShareResolution): Size => {
    const preset = presetsFor(candidate.request.capabilities, sourceOf(candidate.surface)).find(
      (each) => each.resolution === resolution,
    );
    const base =
      preset === undefined
        ? { width: candidate.sourceSize.width, height: candidate.sourceSize.height }
        : { width: preset.maxWidth, height: preset.maxHeight };
    return capture.cap(
      {
        ...candidate.preset,
        maxWidth: base.width,
        maxHeight: base.height,
        frameRate: candidate.preset.frameRate,
      },
      candidate.sourceSize,
    );
  };

  const listenForEnd = (candidate: Session, capturedTrack: MediaStreamTrack) => {
    const onEnded = () => void teardown(candidate, "source_closed", true);
    capturedTrack.addEventListener("ended", onEnded);
    candidate.removeTrackListener = () => capturedTrack.removeEventListener("ended", onEnded);
  };

  /** Ends the share on this side: the encoder, the capture, and if asked the share itself. */
  async function teardown(
    candidate: Session,
    reason: ShareEndedReason,
    stopBackend: boolean,
  ): Promise<void> {
    if (candidate.over) return;
    candidate.over = true;
    if (track === "screen") {
      screenShareDraw.end();
      screenShareControl.end();
    }
    if (candidate.staleTimer !== null) dependencies.clearTimeout(candidate.staleTimer);
    candidate.staleTimer = null;
    if (candidate.statsTimer !== null) dependencies.clearInterval(candidate.statsTimer);
    candidate.statsTimer = null;
    candidate.pipeline?.close();
    candidate.encoder?.stop();
    candidate.removeTrackListener?.();
    stopStream(candidate.stream);
    const handle = stopBackend ? candidate.handle : null;
    // A stop by the user is no news; any other end is shown.
    const ended = reason === "stopped" ? null : { reason };
    if (handle === null) {
      if (session === candidate) {
        session = null;
        update({ ...IDLE, ended });
      }
      return;
    }
    if (session === candidate) update({ ...IDLE, phase: "stopping", ended });
    await handle.stop().catch(() => undefined);
    if (session === candidate) {
      session = null;
      update({ phase: "idle" });
    }
  }

  const applyEncodingTargets = (
    candidate: Session,
    targets: {
      encoding: number;
      bitrateBps: number;
      fps: number;
      size: Size;
    },
  ) => {
    const plan = candidate.plans.find((each) => each.id === targets.encoding);
    if (plan === undefined) return;
    plan.bitrateBps = targets.bitrateBps;
    plan.fps = targets.fps;
    plan.size = targets.size;
    candidate.encoder?.setTargets({
      encoding: targets.encoding,
      bitrateBps: targets.bitrateBps,
      fps: targets.fps,
      size: targets.size,
      choice: plan.choice,
      scale: plan.scale,
      bestFor: plan.bestFor,
    });
    if (targets.encoding === 0) {
      candidate.bitrateBps = targets.bitrateBps;
      candidate.fps = targets.fps;
      candidate.size = targets.size;
    }
  };

  /** What viewers are told: the encoder's size, at the quality's frame rate, and the sound. */
  const streamSettings = (candidate: Session): ShareSettings => ({
    quality: candidate.quality,
    stream: {
      codec: candidate.choice.codec,
      width: candidate.size.width,
      height: candidate.size.height,
      fps: candidate.quality.frameRate,
      audio: candidate.sound,
      low: candidate.lowPlan !== null,
    },
  });

  /** The encoder took its camera shape from the frame: move the plan and tell the viewers. */
  function onEncodingResized(candidate: Session, encoding: number, size: Size) {
    if (!running(candidate)) return;
    const plan = candidate.plans.find((each) => each.id === encoding);
    if (plan === undefined ||
      (plan.size.width === size.width && plan.size.height === size.height)) return;
    plan.size = { ...size };
    if (encoding === 0) {
      candidate.size = { ...size };
      // The camera's own size stays, turned as its frames are: a later larger target needs it.
      const { width, height } = candidate.sourceSize;
      if ((height > width) !== (size.height > size.width)) {
        candidate.sourceSize = { width: height, height: width };
      }
      update({ encoding: encodingOf(candidate) });
      void candidate.handle?.update(streamSettings(candidate)).catch(() => undefined);
    }
  }

  /** The camera cap a target size preset asks for: 640 x 360, or the main shape. */
  const cameraCap = (candidate: Session, resolution: ShareResolution): Size => {
    const base =
      resolution === "p360"
        ? CAMERA_SMALL_SIZE
        : { width: candidate.preset.maxWidth, height: candidate.preset.maxHeight };
    return capture.cap(
      { ...candidate.preset, maxWidth: base.width, maxHeight: base.height },
      candidate.sourceSize,
    );
  };

  /** The backend's targets for the encoder: a bitrate, a frame rate, a size preset. */
  const onTargets = (candidate: Session, targets: EncoderTargets) => {
    if (!running(candidate)) return;
    const plan = candidate.plans.find((each) => each.id === targets.encoding);
    if (plan === undefined) return;
    const main = !candidate.camera || targets.encoding === 0;
    const cap = candidate.camera
      ? cameraCap(candidate, targets.resolution)
      : capOf(candidate, targets.resolution);
    const size = main ? capture.encodeSize(candidate.sourceSize, cap) : plan.size;
    const resized =
      main && (size.width !== candidate.size.width || size.height !== candidate.size.height);
    if (main) {
      candidate.resolution = targets.resolution;
      candidate.mainCap = cap;
      candidate.size = size;
    }
    applyEncodingTargets(candidate, {
      encoding: targets.encoding,
      bitrateBps: targets.bitrateBps,
      fps: targets.fps,
      size,
    });
    if (resized) {
      void capture.constrain(candidate.track, cap, targets.fps).catch(() => undefined);
      void candidate.handle?.update(streamSettings(candidate)).catch(() => undefined);
    }
    if (main) update({ encoding: encodingOf(candidate) });
  };

  /** The share is over on the backend's side already: its own end is awaited a moment. */
  const markStale = (candidate: Session) => {
    if (candidate.staleTimer !== null || candidate.over) return;
    candidate.staleTimer = dependencies.setTimeout(
      () => void teardown(candidate, "call_left", false),
      STALE_END_GRACE_MS,
    );
  };

  /** Where a camera's frames are read (MD-13); a screen's frames are the capture's stream. */
  /**
   * Where the frames of `capturedTrack` are read. A `getUserMedia` track (the camera's, or a video
   * device's) takes the camera's path; a display capture is read by the page.
   */
  const frameInput = async (
    encoder: EncodeClient,
    capturedTrack: MediaStreamTrack,
    surface: PublisherSurface,
  ): Promise<{ input: EncodeFrameInput; path: CameraFramePath }> => {
    if (surface !== "camera" && surface !== "device") {
      return { input: { readable: dependencies.readFrames(capturedTrack) }, path: "page" };
    }
    const capabilities = await encoder
      .workerCapabilities()
      .catch(() => ({ trackProcessor: false }));
    const path = selectCameraFramePath({
      workerTrackProcessor: capabilities.trackProcessor,
      pageTrackProcessor: trackProcessorConstructor() !== undefined,
      hideRotation: surface === "camera" && cameraFramesHideRotation(),
    });
    console.info(`screen share: camera frames read by ${path}`);
    return path === "worker"
      ? { input: { cameraTrack: capturedTrack }, path }
      : { input: { readable: dependencies.readFrames(capturedTrack, path) }, path };
  };

  /** The encoders the page runs, for the host's lifecycle log (test 0.0.1 #47). */
  const encoderReportOf = (candidate: Session): EncoderReport => ({
    encodings: candidate.plans.map((plan) => ({
      id: plan.id,
      codecString: plan.choice.codecString,
      hardwareAsked: plan.choice.hardwareAcceleration === "prefer-hardware",
      hardwareSupported: plan.choice.hardwareAcceleration === "prefer-hardware",
    })),
    cameraFrames: candidate.cameraFrames,
  });

  const handlersOf = (candidate: Session): SharerHandlers => ({
    onTargets: (targets) => onTargets(candidate, targets),
    onKeyframeWanted: (encoding) => {
      if (running(candidate)) candidate.encoder?.requestKeyframe(encoding);
    },
    onNotice: (kind) => {
      if (!running(candidate)) return;
      noticeSeq += 1;
      update({ notice: { kind, seq: noticeSeq } });
    },
    onViewers: (viewers) => {
      if (running(candidate)) update({ viewers });
    },
    // Viewers may ask to draw on or control a screen, never a camera.
    ...(track === "screen" ? screenShareDraw.handlers(() => overlayTargetOf(candidate.track)) : {}),
    ...(track === "screen" ? screenShareControl.handlers(() => overlayTargetOf(candidate.track)) : {}),
    onEnded: (reason) => void teardown(candidate, reason, false),
  });

  /** The 10 s window: what the capture, the encoders and the share did. */
  const collectStats = (candidate: Session) => {
    if (!running(candidate)) return;
    addPublishStats(
      candidate.statsWindow,
      [],
      candidate.pipeline?.stats() ?? emptyPushStats(),
    );
    const settings = candidate.track.getSettings();
    const delivered = candidate.camera
      ? { ...candidate.sourceSize }
      : settings.width === undefined || settings.height === undefined
        ? null
        : { width: settings.width, height: settings.height };
    const { stats, next } = publishStatsOf(
      candidate.statsWindow,
      dependencies.now(),
      track,
      candidate.plans,
      delivered,
    );
    candidate.statsWindow = next;
    update({ stats });
    for (const entry of stats) {
      void dependencies
        .reportStats({
          track,
          encoding: entry.encoding,
          captureFps: entry.captureFps,
          encodeFps: entry.encodeFps,
          encodeMs: entry.encodeMs,
          bitrateBps: entry.bitrateBps,
          keyframes: entry.keyframes,
          droppedFrames:
            entry.droppedEncoderQueue + entry.droppedPipeline + entry.droppedHost,
          deliveredWidth: entry.delivered?.width ?? null,
          deliveredHeight: entry.delivered?.height ?? null,
          askedWidth: entry.asked.width,
          askedHeight: entry.asked.height,
          droppedEncoderQueue: entry.droppedEncoderQueue,
          droppedPipeline: entry.droppedPipeline,
          droppedHost: entry.droppedHost,
          bitsPerPixel: entry.bitsPerPixel,
          receivedFps: 0,
          decodedFps: 0,
          delayMs: 0,
          frozenMs: 0,
          frozenCount: 0,
          path: null,
        })
        .catch(() => undefined);
    }
  };

  /** Picks a source and sets up the share for it. */
  const launch = async (
    request: StartRequest,
    preset: PresetCapability,
    choice: EncoderChoice,
    current: { cancelRequested: boolean },
    cameraLow: CameraEncodingPlan | null,
  ): Promise<ShareResult> => {
    const camera = capture.camera;
    const surface: PublisherSurface = camera ? "camera" : (request.surface ?? "monitor");
    const bestFor: BestFor = camera
      ? "motion"
      : (request.bestFor ??
        request.quality?.bestFor ??
        (preset.frameRate >= 60 ? "motion" : "text"));
    const quality = qualityOf(request, preset, camera, bestFor);
    const captured = await capture.open(request, preset);
    if (!captured.ok) {
      idle();
      return { ok: false, ...captured.failure };
    }
    update({ phase: "starting" });
    if (current.cancelRequested || request.current?.() === false) {
      stopStream(captured.stream);
      idle();
      return { ok: false, reason: "cancelled" };
    }

    const screenCap = capture.cap(preset, null);
    const sourceSize = camera
      ? captured.size
      : insideCap(captured.size, screenCap)
        ? captured.size
        : await capture.constrain(captured.track, screenCap, preset.frameRate);
    const mainCap = capture.cap(preset, camera ? sourceSize : null);
    const size = capture.encodeSize(sourceSize, mainCap);
    captured.track.contentHint = capture.hint(bestFor);
    const plans: EncodeEncoding[] = [{
      id: 0,
      choice,
      size,
      fps: preset.frameRate,
      bitrateBps: camera ? preset.targetBps : targetBpsFor(preset, bestFor),
      keyframeIntervalMs: camera ? CAMERA_KEYFRAME_INTERVAL_MS : undefined,
      scale: false,
      bestFor,
    }];
    if (cameraLow !== null) {
      plans.push({
        id: 1,
        choice: cameraLow.encoder,
        size: { width: cameraLow.encoding.width, height: cameraLow.encoding.height },
        fps: cameraLow.encoding.fps,
        bitrateBps: cameraLow.encoding.targetBps,
        keyframeIntervalMs: CAMERA_KEYFRAME_INTERVAL_MS,
        scale: true,
      });
    }
    const candidate: Session = {
      request,
      surface,
      camera,
      quality,
      preset,
      choice,
      resolution: quality.resolution,
      stream: captured.stream,
      track: captured.track,
      sourceSize,
      mainCap,
      lowPlan: cameraLow,
      size,
      fps: preset.frameRate,
      bitrateBps: camera ? preset.targetBps : targetBpsFor(preset, bestFor),
      plans,
      bestFor,
      sound: request.soundAvailable === true && request.sound === true,
      soundAvailable: request.soundAvailable === true,
      facing: captured.facing,
      cameraFrames: "page",
      encoder: null,
      handle: null,
      over: false,
      busy: false,
      pipeline: null,
      staleTimer: null,
      removeTrackListener: null,
      statsWindow: createPublishStatsWindow(dependencies.now()),
      statsTimer: null,
    };
    session = candidate;
    listenForEnd(candidate, candidate.track);

    let input: EncodeFrameInput;
    try {
      const encoder = dependencies.createEncoder({
        onBatch: (batch) => {
          if (!running(candidate)) return;
          addPublishStats(
            candidate.statsWindow,
            batch.stats,
            candidate.pipeline?.stats() ?? emptyPushStats(),
          );
          candidate.pipeline?.accept(batch);
        },
        onError: () => {
          void reportMediaError({ source: "encoder", name: "EncoderError" }).catch(() => undefined);
          void teardown(candidate, "encoder_failed", true);
        },
        onResize: (encoding, size) => onEncodingResized(candidate, encoding, size),
      });
      candidate.encoder = encoder;
      const given = await frameInput(encoder, candidate.track, candidate.surface);
      candidate.cameraFrames = given.path;
      input = given.input;
    } catch (error) {
      reportPageMediaError("encoder", error);
      await teardown(candidate, "encoder_failed", false);
      return { ok: false, reason: "capture_failed", name: error instanceof Error ? error.name : "Error" };
    }

    let handle: ShareHandle;
    try {
      handle = await dependencies.start(
        streamSettings(candidate),
        handlersOf(candidate),
        encoderReportOf(candidate),
      );
    } catch (error) {
      await teardown(candidate, "stopped", false);
      idle();
      return { ok: false, reason: "backend", code: dependencies.errorCode(error) };
    }
    candidate.handle = handle;
    if (candidate.over) {
      // The source went away while the share was starting: the share it started is stopped.
      await handle.stop().catch(() => undefined);
      idle();
      return { ok: false, reason: "cancelled" };
    }
    if (current.cancelRequested) {
      await teardown(candidate, "stopped", true);
      return { ok: false, reason: "cancelled" };
    }

    try {
      const encoder = candidate.encoder;
      if (encoder === null) return { ok: false, reason: "cancelled" };
      candidate.pipeline = createPushPipeline(
        { push: (batch) => handle.pushBatch(batch), errorCode: dependencies.errorCode },
        {
          requestKeyframe: (encoding) => encoder.requestKeyframe(encoding),
          onStale: () => markStale(candidate),
          onFailed: () => void teardown(candidate, "encoder_failed", true),
        },
      );
      encoder.start({
        ...input,
        encodings: candidate.plans,
        generation: BigInt(handle.generation),
        track,
      });
    } catch (error) {
      reportPageMediaError("encoder", error);
      await teardown(candidate, "encoder_failed", true);
      return { ok: false, reason: "capture_failed", name: error instanceof Error ? error.name : "Error" };
    }
    update({
      phase: "live",
      generation: handle.generation,
      encoding: encodingOf(candidate),
      preview: candidate.stream,
      sound: candidate.sound,
      soundAvailable: candidate.soundAvailable,
      facing: candidate.facing,
      bestFor: camera ? null : candidate.bestFor,
    });
    candidate.statsTimer = dependencies.setInterval(() => collectStats(candidate), 10_000);
    return { ok: true };
  };

  const start = async (request: StartRequest): Promise<ShareResult> => {
    if (attempt !== null || session !== null) return { ok: false, reason: "busy" };
    const camera = capture.camera;
    const quality: ShareQuality = request.quality ?? {
      resolution: "p1080",
      frameRate: 30,
      bestFor: "motion",
    };
    let preset: PresetCapability | undefined;
    let lowPlan: CameraEncodingPlan | null = null;
    if (camera) {
      const main = request.capabilities.cameraMain;
      if (main === null || main === undefined) return { ok: false, reason: "unsupported" };
      const small = isMobileRuntime() && request.oneToOne !== true;
      const mainSmall = request.capabilities.cameraMainSmall ?? null;
      const mainPlan = small && mainSmall !== null ? mainSmall : main;
      preset = cameraPresetAt(
        mainPlan,
        small ? CAMERA_SMALL_SIZE : { width: main.encoding.width, height: main.encoding.height },
      );
      const wantedLow =
        dependencies.publishesCameraLow === true
          ? (request.capabilities.cameraLow ?? null)
          : null;
      if (wantedLow !== null) {
        const dual = await (dependencies.dualEncoders ?? dualEncoderSupport)(
          dualPlanOf(main),
          dualPlanOf(wantedLow),
        );
        if (dual) {
          lowPlan = wantedLow;
        } else {
          // Two encoder sessions do not run: main only, at 360p30.
          const fallback: CameraEncodingPlan = {
            encoding: { ...main.encoding, width: CAMERA_SMALL_SIZE.width, height: CAMERA_SMALL_SIZE.height, fps: 30 },
            encoder: mainSmall?.encoder ?? main.encoder,
          };
          preset = cameraPresetAt(fallback, CAMERA_SMALL_SIZE);
        }
      }
    } else {
      preset = presetOf(
        request.capabilities,
        quality.resolution,
        quality.frameRate,
        sourceOf(request.surface ?? "monitor"),
      );
    }
    // A video device needs no display capture, only a preset its page encoder takes.
    const displayCapture = !camera && request.surface !== "device";
    if ((displayCapture && !request.capabilities.canCapture) || preset === undefined || preset.encoder === null) {
      return { ok: false, reason: "unsupported" };
    }
    const current = { cancelRequested: false };
    attempt = current;
    update({
      ...IDLE,
      phase: "picking",
      surface: camera ? "camera" : (request.surface ?? "monitor"),
      quality: camera
        ? qualityOf(request, preset, true, "motion")
        : qualityOf(request, preset, false, request.bestFor ?? quality.bestFor),
    });
    try {
      return await launch(request, preset, preset.encoder, current, lowPlan);
    } finally {
      attempt = null;
    }
  };

  const changeSource = async (): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return { ok: false, reason: "busy" };
    }
    candidate.busy = true;
    update({ changing: true });
    const previousTrack = candidate.track;
    // Opening the other camera can end the current track before getUserMedia resolves.
    // That belongs to this handoff, not to the lifetime of the whole share.
    if (candidate.camera) candidate.removeTrackListener?.();
    try {
      const captured = await capture.reopen(
        {
          surface: candidate.surface === "camera" ? "monitor" : candidate.surface,
          deviceId: candidate.request.deviceId ?? null,
          quality: candidate.quality,
          facing: candidate.facing,
          bestFor: candidate.bestFor,
        },
        candidate.preset,
      );
      if (!captured.ok) return { ok: false, ...captured.failure };
      if (!running(candidate) || candidate.encoder === null || candidate.handle === null) {
        stopStream(captured.stream);
        return { ok: false, reason: "cancelled" };
      }
      // The stream goes on with the new source: its first frame is a keyframe.
      const previous = candidate.stream;
      candidate.removeTrackListener?.();
      candidate.stream = captured.stream;
      candidate.track = captured.track;
      listenForEnd(candidate, captured.track);
      candidate.sourceSize = captured.size;
      candidate.facing = captured.facing;
      const source = await frameInput(candidate.encoder, captured.track, candidate.surface);
      candidate.cameraFrames = source.path;
      candidate.encoder.replaceSource(source.input);
      const cap = capture.cap(candidate.preset, candidate.camera ? captured.size : null);
      const size = capture.encodeSize(captured.size, cap);
      const resized = size.width !== candidate.size.width || size.height !== candidate.size.height;
      candidate.mainCap = cap;
      candidate.size = size;
      if (resized) {
        applyEncodingTargets(candidate, {
          encoding: 0,
          bitrateBps: candidate.bitrateBps,
          fps: candidate.fps,
          size,
        });
      }
      void capture.constrain(captured.track, cap, candidate.fps).catch(() => undefined);
      stopStream(previous);
      update({ preview: captured.stream, encoding: encodingOf(candidate), facing: candidate.facing });
      if (resized) {
        await candidate.handle.update(streamSettings(candidate)).catch(() => undefined);
      }
      if (track === "screen") {
        screenShareControl.retarget();
        screenShareDraw.retarget();
      }
      return { ok: true };
    } finally {
      if (candidate.camera && running(candidate) && candidate.track === previousTrack) {
        if (previousTrack.readyState === "ended") await teardown(candidate, "source_closed", true);
        else listenForEnd(candidate, previousTrack);
      }
      candidate.busy = false;
      if (session === candidate) update({ changing: false });
    }
  };

  const setQuality = async (next: ShareQuality): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return { ok: false, reason: "busy" };
    }
    if (candidate.camera) return { ok: false, reason: "unsupported" };
    const preset = presetOf(
      candidate.request.capabilities,
      next.resolution,
      next.frameRate,
      sourceOf(candidate.surface),
    );
    if (
      preset === undefined ||
      preset.encoder === null ||
      preset.encoder.codec !== candidate.choice.codec
    ) {
      return { ok: false, reason: "unsupported" };
    }
    if (
      candidate.quality.resolution === next.resolution &&
      candidate.quality.frameRate === next.frameRate
    ) {
      return { ok: true };
    }
    candidate.busy = true;
    update({ changing: true });
    const bestFor: BestFor =
      next.frameRate === 60 ? "motion" : next.frameRate === 15 ? "text" : candidate.bestFor;
    candidate.bestFor = bestFor;
    candidate.track.contentHint = capture.hint(bestFor);
    const before = {
      quality: candidate.quality,
      preset: candidate.preset,
      choice: candidate.choice,
      resolution: candidate.resolution,
      sourceSize: candidate.sourceSize,
      size: candidate.size,
      fps: candidate.fps,
      bitrateBps: candidate.bitrateBps,
    };
    const apply = async (
      quality: ShareQuality,
      chosen: PresetCapability,
      choice: EncoderChoice,
      cap: Size,
      fps: number,
      bitrateBps: number,
    ) => {
      candidate.quality = quality;
      candidate.bestFor = quality.bestFor;
      candidate.preset = chosen;
      candidate.choice = choice;
      const plan = candidate.plans.find((each) => each.id === 0);
      if (plan !== undefined) {
        plan.choice = choice;
        plan.bestFor = quality.bestFor;
      }
      candidate.resolution = quality.resolution;
      candidate.track.contentHint = capture.hint(candidate.bestFor);
      // The capture is asked for the new size first: a larger cap needs a larger capture.
      candidate.sourceSize = await capture.constrain(candidate.track, cap, fps);
      candidate.size = capture.encodeSize(candidate.sourceSize, cap);
      if (!running(candidate)) return;
      applyEncodingTargets(candidate, {
        encoding: 0,
        bitrateBps,
        fps,
        size: candidate.size,
      });
      update({ quality, bestFor: candidate.bestFor, encoding: encodingOf(candidate) });
    };
    try {
      await apply(
        next,
        preset,
        preset.encoder,
        { width: preset.maxWidth, height: preset.maxHeight },
        preset.frameRate,
        targetBpsFor(preset, next.bestFor),
      );
      if (!running(candidate) || candidate.handle === null) {
        return { ok: false, reason: "cancelled" };
      }
      try {
        await candidate.handle.update(streamSettings(candidate));
      } catch (error) {
        if (running(candidate)) {
          candidate.sourceSize = before.sourceSize;
          await apply(
            before.quality,
            before.preset,
            before.choice,
            capOf(candidate, before.quality.resolution),
            before.fps,
            before.bitrateBps,
          );
          candidate.resolution = before.resolution;
        }
        return { ok: false, reason: "backend", code: dependencies.errorCode(error) };
      }
      return { ok: true };
    } finally {
      candidate.busy = false;
      if (session === candidate) update({ changing: false });
    }
  };

  const setBestFor = async (bestFor: BestFor): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return { ok: false, reason: "busy" };
    }
    if (candidate.camera) return { ok: false, reason: "unsupported" };
    if (candidate.bestFor === bestFor) return { ok: true };
    candidate.bestFor = bestFor;
    candidate.quality = { ...candidate.quality, bestFor };
    const plan = candidate.plans.find((each) => each.id === 0);
    const bitrateBps = targetBpsFor(candidate.preset, bestFor);
    candidate.bitrateBps = bitrateBps;
    if (plan !== undefined) {
      plan.bestFor = bestFor;
      plan.bitrateBps = bitrateBps;
    }
    candidate.track.contentHint = capture.hint(bestFor);
    candidate.encoder?.setTargets({
      encoding: 0,
      bitrateBps,
      fps: candidate.fps,
      size: candidate.size,
      choice: candidate.choice,
      scale: plan?.scale,
      bestFor,
    });
    update({ bestFor, quality: candidate.quality });
    try {
      await candidate.handle?.update(streamSettings(candidate));
    } catch (error) {
      return { ok: false, reason: "backend", code: dependencies.errorCode(error) };
    }
    return { ok: true };
  };

  const setSound = async (on: boolean): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return { ok: false, reason: "busy" };
    }
    if (!candidate.soundAvailable) return { ok: false, reason: "unsupported" };
    if (candidate.sound === on) return { ok: true };
    candidate.busy = true;
    candidate.sound = on;
    update({ changing: true, sound: on });
    try {
      if (candidate.handle === null) return { ok: false, reason: "cancelled" };
      try {
        await candidate.handle.update(streamSettings(candidate));
      } catch (error) {
        if (running(candidate)) {
          candidate.sound = !on;
          update({ sound: !on });
        }
        return { ok: false, reason: "backend", code: dependencies.errorCode(error) };
      }
      return running(candidate) ? { ok: true } : { ok: false, reason: "cancelled" };
    } finally {
      candidate.busy = false;
      if (session === candidate) update({ changing: false });
    }
  };

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    start,
    changeSource,
    setQuality,
    setBestFor,
    setSound,
    async stop() {
      if (attempt !== null) {
        attempt.cancelRequested = true;
        return;
      }
      if (session !== null) await teardown(session, "stopped", true);
    },
    dismissEnded() {
      update({ ended: null });
    },
  };
}

/** A camera's periodic keyframe: a viewer that lost a frame sees a whole picture within it. */
const CAMERA_KEYFRAME_INTERVAL_MS = 3_000;

interface TrackProcessor {
  readable: ReadableStream<VideoFrame>;
}

type TrackProcessorConstructor = new (init: { track: MediaStreamTrack }) => TrackProcessor;

/** `MediaStreamTrackProcessor` is Chromium's, and not in the DOM library. */
function trackProcessorConstructor(): TrackProcessorConstructor | undefined {
  const constructor = (globalThis as { MediaStreamTrackProcessor?: TrackProcessorConstructor })
    .MediaStreamTrackProcessor;
  return constructor;
}

/** The publisher's view of the real webview and bridge. */
function browserDependencies(track: MediaTrack): ShareControllerDependencies {
  return {
    arm: armScreenCapture,
    disarm: disarmScreenCapture,
    start: (settings, handlers, encoder) => startPublication(track, settings, handlers, encoder),
    getDisplayMedia: (options) => navigator.mediaDevices.getDisplayMedia(options),
    getUserMedia: (constraints) => navigator.mediaDevices.getUserMedia(constraints),
    readFrames: (track, path) => {
      const Processor = path === "video" ? undefined : trackProcessorConstructor();
      return Processor === undefined ? cameraFrames(track) : new Processor({ track }).readable;
    },
    createEncoder: (handlers) => createEncodeClient(handlers),
    errorCode: commandErrorCode,
    setTimeout: (callback, ms) => window.setTimeout(callback, ms),
    clearTimeout: (timer) => window.clearTimeout(timer),
    setInterval: (callback, ms) => window.setInterval(callback, ms),
    clearInterval: (timer) => window.clearInterval(timer),
    now: () => Date.now(),
    reportStats: reportMediaStats,
    publishesCameraLow: true,
    dualEncoders: dualEncoderSupport,
  };
}

/**
 * The screen publisher: the page's capture, or the native one on macOS (`nativeShareController.ts`),
 * as the capabilities say.
 */
export function createScreenPublisher(): ShareController {
  const dependencies = browserDependencies("screen");
  return createRoutedShareController(
    createPublisher("screen", screenCapture(dependencies), dependencies),
    createNativeShareController(nativeShareDependencies()),
  );
}

/**
 * The camera publisher: the page's own capture and encoding, opening the camera `choice` names
 * and telling when the default one stands in.
 */
export function createCameraPublisher(
  choice: Pick<ShareControllerDependencies, "preferredCamera" | "cameraFallback"> = {},
): ShareController {
  const dependencies = { ...browserDependencies("camera"), ...choice };
  return createPublisher("camera", cameraCapture(dependencies), dependencies);
}

