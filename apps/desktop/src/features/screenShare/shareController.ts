// The share controller (T13, SS4; `docs/design/screen-share.md`, "Capture: webview or native"
// and "Encoding"): the sharer's side of a screen share in the webview, for the Go Live modal and
// the live panel (SS6) to drive and to show.
//
//   const result = await shareController.start({ surface: "monitor", quality, capabilities });
//   shareController.subscribe(listener); shareController.getState()  // for `useSyncExternalStore`
//   await shareController.changeSource(); await shareController.setQuality(next);
//   await shareController.setSound(false); await shareController.stop();
//
// `start` opens the platform's source picker with the chosen kind preselected (`getDisplayMedia`,
// armed with the host first), goes live in the call through the bridge, and runs the whole
// chain: the capture track's frames go to the encode worker (`encodeRuntime.ts`), each encoded
// frame is pushed to the share (`pushPipeline.ts`, `bridge/screenShareBridge.ts`), and what the
// share tells its sharer is applied -- the targets to encode at, a keyframe to make. The share
// ends when the user stops it, the shared window or screen goes away (`source_closed`), the
// encoder fails (`encoder_failed`), or the backend ends it: the call ended, the standing fell
// to Listen, the app locked.
//
//   - Every action is one at a time. While a picker is open, a start is under way, or a change of
//     source or quality is in flight, another `start`, `changeSource` or `setQuality` answers
//     `busy` and opens no second picker.
//   - A picker that is cancelled is no error: `start` answers `cancelled` and changes nothing,
//     and a live share goes on when the picker of `changeSource` is cancelled.
//   - `changeSource` opens the picker again; the stream goes on and the next frame from the new
//     source is a keyframe. `setQuality` reconfigures the encoder and viewers get a keyframe. The
//     codec of a session does not change: a quality whose encoder is of another codec answers
//     `unsupported` (`state.encoding.codec` tells which codec the session uses).
//   - The share's sound (SS7) is captured by the host, not the page: `start` asks for it with
//     `sound` where the host said it can (`soundAvailable`), and `setSound` turns it on or off
//     while live, one action at a time like a change of quality. Where sound cannot be captured,
//     `setSound` answers `unsupported`.
//   - The local preview is `state.preview`, the captured stream itself and never decoded: a muted
//     `<video>` with it as `srcObject` shows it.
//   - `state.ended` says why the last share ended until the next start or `dismissEnded()`; a
//     stop by the user leaves it `null`.
//   - A DM call's camera (`surface: "camera"`) is a share like a screen's: `getUserMedia` at the
//     camera preset (`capabilities.cameraPreset`) with the front camera first, its stream info
//     saying `camera`. `changeSource` flips to the other camera (`state.facing`); the stream goes
//     on, and the next frame is a keyframe. A refused camera answers `capture_denied`.
//   - A frame the share cannot take, or turns back, breaks the chain a viewer decodes: frames
//     are dropped up to the next keyframe, which the encoder is asked for. The capture never
//     waits for a push.

import { commandErrorCode } from "../../bridge/backend";
import {
  armScreenCapture,
  disarmScreenCapture,
  reportMediaError,
  reportPageMediaError,
  startPublication,
  type EncoderReport,
  type EncoderTargets,
  type ScreenShareCodec,
  type ShareEndReason,
  type ShareHandle,
  type ShareNotice,
  type ShareQuality,
  type SharerHandlers,
  type ShareResolution,
  type MediaTrack,
  type ShareSettings,
  type StreamPeer,
} from "../../bridge/screenShareBridge";

import { presetOf, type PresetCapability, type ScreenShareCapabilities } from "./capabilityProbe";
import { cameraFrames } from "./cameraFrames";
import { createEncodeClient, type EncodeClient, type EncodeHandlers } from "./encodeClient";
import {
  createNativeShareController,
  createRoutedShareController,
  nativeShareDependencies,
} from "./nativeShareController";
import { createPushPipeline, type PushPipeline } from "./pushPipeline";
import { contentHintFor, fitSize, type EncoderChoice, type Size } from "./screenSharePresets";

export type ShareSurface = "monitor" | "window";

/** What a share sends: a screen surface, or (a DM call's) camera. */
export type ShareSource = ShareSurface | "camera";

/** Which camera a camera share sends: the front one, or the back one. */
export type CameraFacing = "user" | "environment";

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
  codec: ScreenShareCodec;
  /** The size and frame rate the encoder produces now, and the bitrate it aims for. */
  width: number;
  height: number;
  fps: number;
  bitrateBps: number;
  hardware: boolean;
}

export interface ShareControllerState {
  phase: SharePhase;
  surface: ShareSource | null;
  quality: ShareQuality | null;
  /** The share's number, as decimal text, once it is live. */
  generation: string | null;
  encoding: ShareEncoding | null;
  /** Everyone who watches now, relayed viewers included. */
  viewers: StreamPeer[];
  /** The latest lowering of the quality; `seq` grows with each, so a toast fires once. */
  /** The last notice, numbered: the share's own, or `sound_blocked` from a native capture. */
  notice: { kind: ShareNotice | "sound_blocked"; seq: number } | null;
  /** Why the last share ended, `null` after a stop by the user. */
  ended: { reason: ShareEndedReason } | null;
  /** A change of source, quality or sound is in flight. */
  changing: boolean;
  /** The captured stream, for the local preview. */
  preview: MediaStream | null;
  /** The share carries the sound the system plays. */
  sound: boolean;
  /** The host can capture the system's sound: the sound can be turned on and off. */
  soundAvailable: boolean;
  /** The camera a camera share sends, `null` for a screen. */
  facing: CameraFacing | null;
}

export interface StartRequest {
  surface: ShareSource;
  quality: ShareQuality;
  capabilities: ScreenShareCapabilities;
  /** Lifetime of the call that requested automatic camera capture. */
  current?: () => boolean;
  /** Whether the host can capture the system's sound (`ScreenShareSettings.streamAudio`). */
  soundAvailable?: boolean;
  /** Include the sound the system plays; only where `soundAvailable`. */
  sound?: boolean;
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

export type ShareResult = { ok: true } | ({ ok: false } & ShareFailure);

export interface ShareController {
  getState(): ShareControllerState;
  subscribe(listener: () => void): () => void;
  start(request: StartRequest): Promise<ShareResult>;
  changeSource(): Promise<ShareResult>;
  setQuality(quality: ShareQuality): Promise<ShareResult>;
  /** Turns the share's sound on or off; viewers hear of it with the stream's info. */
  setSound(on: boolean): Promise<ShareResult>;
  /** Stops the share, or takes back a start that is under way. */
  stop(): Promise<void>;
  /** Forgets why the last share ended. */
  dismissEnded(): void;
}

/** What the controller needs of the webview and the bridge, so a test can stand in for them. */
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
  readFrames(track: MediaStreamTrack): ReadableStream<VideoFrame>;
  createEncoder(handlers: EncodeHandlers): EncodeClient;
  errorCode(error: unknown): string;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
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
};

/** Everything one share holds while it runs. */
interface Session {
  request: StartRequest;
  surface: ShareSource;
  quality: ShareQuality;
  choice: EncoderChoice;
  /** The size preset the encoder works at: the quality's, or one below it. */
  resolution: ShareResolution;
  stream: MediaStream;
  track: MediaStreamTrack;
  /** The size the capture delivers, under the quality's cap. */
  sourceSize: Size;
  /** The size the encoder produces now. */
  size: Size;
  fps: number;
  bitrateBps: number;
  /** The share carries the system's sound. */
  sound: boolean;
  soundAvailable: boolean;
  /** The camera it sends, `null` for a screen. */
  facing: CameraFacing | null;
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
}

/** A capture the picker returned, or why it did not. */
type Captured =
  | { ok: true; stream: MediaStream; track: MediaStreamTrack }
  | { ok: false; failure: ShareFailure };

function stopStream(stream: MediaStream): void {
  for (const track of stream.getTracks()) track.stop();
}

/** A closed picker is a `NotAllowedError` (or an abort); anything else is a real failure. */
function classifyCaptureError(error: unknown): ShareFailure {
  const name = error instanceof Error ? error.name : "UnknownError";
  if (name === "NotAllowedError" || name === "AbortError") return { reason: "cancelled" };
  return { reason: "capture_failed", name };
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

export function createShareController(
  track: MediaTrack,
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

  const idle = () => update({ phase: "idle", surface: null, quality: null, changing: false });

  /** Whether `candidate` is the share that runs now. */
  const running = (candidate: Session) => session === candidate && !candidate.over;

  /** The largest size the preset of `resolution` encodes at; a portrait camera's stands up. */
  const capOf = (candidate: Session, resolution: ShareResolution): Size => {
    const cap = presetCap(candidate, resolution);
    return candidate.facing === null ? cap : upright(cap, candidate.sourceSize);
  };

  /** The preset's own cap, as the host lists it. */
  const presetCap = (candidate: Session, resolution: ShareResolution): Size => {
    const preset = candidate.request.capabilities.presets.find(
      (each) => each.resolution === resolution,
    );
    return preset === undefined
      ? candidate.sourceSize
      : { width: preset.maxWidth, height: preset.maxHeight };
  };

  /** Asks for the camera facing `facing`, about 1280 x 720 and inside `cap`, at `fps`. */
  const captureCamera = async (facing: CameraFacing, cap: Size, fps: number): Promise<Captured> => {
    // Either way up: a phone held upright sends portrait frames.
    const longest = Math.max(cap.width, cap.height);
    try {
      const stream = await dependencies.getUserMedia({
        video: {
          facingMode: { ideal: facing },
          width: { ideal: CAMERA_IDEAL.width, max: longest },
          height: { ideal: CAMERA_IDEAL.height, max: longest },
          frameRate: { ideal: fps, max: CAMERA_MAX_FPS },
        },
        audio: false,
      });
      const [track] = stream.getVideoTracks();
      if (track === undefined) {
        stopStream(stream);
        return { ok: false, failure: { reason: "capture_failed", name: "NoVideoTrack" } };
      }
      track.contentHint = "motion";
      return { ok: true, stream, track };
    } catch (error) {
      const name = error instanceof Error ? error.name : "UnknownError";
      reportPageMediaError("camera", error);
      // A refused camera is no closed picker: it is shown.
      if (name === "NotAllowedError" || name === "SecurityError") {
        return { ok: false, failure: { reason: "capture_denied" } };
      }
      return { ok: false, failure: { reason: "capture_failed", name } };
    }
  };

  /** Asks the platform's picker for a source of `surface` under `cap` at `fps`. */
  const capture = async (surface: ShareSurface, cap: Size, fps: number): Promise<Captured> => {
    try {
      await dependencies.arm();
    } catch (error) {
      return { ok: false, failure: { reason: "backend", code: dependencies.errorCode(error) } };
    }
    try {
      const stream = await dependencies.getDisplayMedia({
        video: {
          displaySurface: surface,
          frameRate: { ideal: fps, max: fps },
          width: { max: cap.width },
          height: { max: cap.height },
        },
        audio: false,
      });
      const [track] = stream.getVideoTracks();
      if (track === undefined) {
        stopStream(stream);
        return { ok: false, failure: { reason: "capture_failed", name: "NoVideoTrack" } };
      }
      // Text stays sharp and the frame rate drops first, except at 60 fps.
      track.contentHint = contentHintFor(fps);
      return { ok: true, stream, track };
    } catch (error) {
      reportPageMediaError("screen", error);
      return { ok: false, failure: classifyCaptureError(error) };
    } finally {
      await dependencies.disarm().catch(() => undefined);
    }
  };

  const sizeOf = (track: MediaStreamTrack, fallback: Size): Size => {
    const settings = track.getSettings();
    return { width: settings.width ?? fallback.width, height: settings.height ?? fallback.height };
  };

  /** Best effort: asks the capture for no more than the encoder needs. */
  const limitCapture = (track: MediaStreamTrack, cap: Size, fps: number): Promise<void> =>
    track
      .applyConstraints({
        width: { max: cap.width },
        height: { max: cap.height },
        frameRate: { max: fps },
      })
      .catch(() => undefined);

  const listenForEnd = (candidate: Session, track: MediaStreamTrack) => {
    const onEnded = () => void teardown(candidate, "source_closed", true);
    track.addEventListener("ended", onEnded);
    candidate.removeTrackListener = () => track.removeEventListener("ended", onEnded);
  };

  /** Ends the share on this side: the encoder, the capture, and if asked the share itself. */
  async function teardown(
    candidate: Session,
    reason: ShareEndedReason,
    stopBackend: boolean,
  ): Promise<void> {
    if (candidate.over) return;
    candidate.over = true;
    if (candidate.staleTimer !== null) dependencies.clearTimeout(candidate.staleTimer);
    candidate.staleTimer = null;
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

  const applyEncoderTargets = (
    candidate: Session,
    targets: { bitrateBps: number; fps: number; size: Size },
  ) => {
    candidate.bitrateBps = targets.bitrateBps;
    candidate.fps = targets.fps;
    candidate.encoder?.setTargets({
      bitrateBps: targets.bitrateBps,
      fps: targets.fps,
      size: targets.size,
      choice: candidate.choice,
    });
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
    },
  });

  /** The backend's targets for the encoder: a bitrate, a frame rate, a size preset. */
  const onTargets = (candidate: Session, targets: EncoderTargets) => {
    if (!running(candidate)) return;
    const cap = capOf(candidate, targets.resolution);
    const size = fitSize(candidate.sourceSize, cap);
    const resized = size.width !== candidate.size.width || size.height !== candidate.size.height;
    candidate.resolution = targets.resolution;
    candidate.size = size;
    applyEncoderTargets(candidate, { bitrateBps: targets.bitrateBps, fps: targets.fps, size });
    if (resized) {
      void limitCapture(candidate.track, cap, targets.fps);
      void candidate.handle?.update(streamSettings(candidate)).catch(() => undefined);
    }
    update({ encoding: encodingOf(candidate) });
  };

  /** The share is over on the backend's side already: its own end is awaited a moment. */
  const markStale = (candidate: Session) => {
    if (candidate.staleTimer !== null || candidate.over) return;
    candidate.staleTimer = dependencies.setTimeout(
      () => void teardown(candidate, "call_left", false),
      STALE_END_GRACE_MS,
    );
  };

  const handlersOf = (candidate: Session): SharerHandlers => ({
    onTargets: (targets) => onTargets(candidate, targets),
    onKeyframeWanted: (encoding) => {
      // M4's page makes one encoding; a camera's low one arrives with M5.
      if (running(candidate) && encoding === 0) candidate.encoder?.requestKeyframe();
    },
    onNotice: (kind) => {
      if (!running(candidate)) return;
      noticeSeq += 1;
      update({ notice: { kind, seq: noticeSeq } });
    },
    onViewers: (viewers) => {
      if (running(candidate)) update({ viewers });
    },
    onEnded: (reason) => void teardown(candidate, reason, false),
  });

  /** Picks a source and sets up the share for it. */
  const launch = async (
    request: StartRequest,
    preset: PresetCapability,
    choice: EncoderChoice,
    current: { cancelRequested: boolean },
  ): Promise<ShareResult> => {
    const { surface, quality } = request;
    const facing: CameraFacing | null = surface === "camera" ? "user" : null;
    const cap = { width: preset.maxWidth, height: preset.maxHeight };
    const captured =
      surface === "camera"
        ? await captureCamera("user", cap, preset.frameRate)
        : await capture(surface, cap, preset.frameRate);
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

    const sourceSize = sizeOf(captured.track, cap);
    const encodeCap = facing === null ? cap : upright(cap, sourceSize);
    const candidate: Session = {
      request,
      surface,
      quality,
      choice,
      resolution: quality.resolution,
      stream: captured.stream,
      track: captured.track,
      sourceSize,
      size: fitSize(sourceSize, encodeCap),
      fps: preset.frameRate,
      bitrateBps: preset.targetBps,
      sound: request.soundAvailable === true && request.sound === true,
      soundAvailable: request.soundAvailable === true,
      facing,
      encoder: null,
      handle: null,
      over: false,
      busy: false,
      pipeline: null,
      staleTimer: null,
      removeTrackListener: null,
    };
    session = candidate;
    listenForEnd(candidate, candidate.track);

    let handle: ShareHandle;
    try {
      handle = await dependencies.start(streamSettings(candidate), handlersOf(candidate), {
        codecString: candidate.choice.codecString,
        hardware: candidate.choice.hardwareAcceleration === "prefer-hardware",
        temporalLayers: candidate.choice.scalabilityMode !== undefined,
      });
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
      const encoder = dependencies.createEncoder({
        onFrame: (frame) => {
          if (running(candidate)) candidate.pipeline?.accept(frame);
        },
        onError: () => {
          void reportMediaError({ source: "encoder", name: "EncoderError" }).catch(() => undefined);
          void teardown(candidate, "encoder_failed", true);
        },
      });
      candidate.encoder = encoder;
      candidate.pipeline = createPushPipeline(
        { push: (messages) => handle.push(messages), errorCode: dependencies.errorCode },
        {
          requestKeyframe: () => encoder.requestKeyframe(),
          onStale: () => markStale(candidate),
          onFailed: () => void teardown(candidate, "encoder_failed", true),
        },
      );
      encoder.start({
        readable: dependencies.readFrames(candidate.track),
        choice: candidate.choice,
        size: candidate.size,
        fps: candidate.fps,
        bitrateBps: candidate.bitrateBps,
        generation: BigInt(handle.generation),
        track,
        encoding: 0,
        keyframeIntervalMs: candidate.facing === null ? undefined : CAMERA_KEYFRAME_INTERVAL_MS,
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
    });
    return { ok: true };
  };

  const start = async (request: StartRequest): Promise<ShareResult> => {
    if (attempt !== null || session !== null) return { ok: false, reason: "busy" };
    const { surface, quality, capabilities } = request;
    const camera = surface === "camera";
    const preset = camera
      ? (capabilities.cameraPreset ?? undefined)
      : presetOf(capabilities, quality.resolution, quality.frameRate);
    if ((!camera && !capabilities.canCapture) || preset === undefined || preset.encoder === null) {
      return { ok: false, reason: "unsupported" };
    }
    const current = { cancelRequested: false };
    attempt = current;
    update({ ...IDLE, phase: "picking", surface, quality });
    try {
      return await launch(request, preset, preset.encoder, current);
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
    const camera = candidate.surface === "camera";
    if (camera) candidate.removeTrackListener?.();
    try {
      const facing = flipped(candidate.facing);
      const cap =
        facing === null
          ? capOf(candidate, candidate.quality.resolution)
          : presetCap(candidate, candidate.quality.resolution);
      const surface = candidate.surface;
      const captured =
        surface === "camera"
          ? await captureCamera(facing ?? "user", cap, candidate.quality.frameRate)
          : await capture(surface, cap, candidate.quality.frameRate);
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
      candidate.sourceSize = sizeOf(captured.track, cap);
      candidate.facing = facing;
      candidate.encoder.replaceSource(dependencies.readFrames(captured.track));
      const size = fitSize(candidate.sourceSize, capOf(candidate, candidate.resolution));
      const resized = size.width !== candidate.size.width || size.height !== candidate.size.height;
      candidate.size = size;
      if (resized) {
        applyEncoderTargets(candidate, {
          bitrateBps: candidate.bitrateBps,
          fps: candidate.fps,
          size,
        });
      }
      void limitCapture(captured.track, capOf(candidate, candidate.resolution), candidate.fps);
      stopStream(previous);
      update({ preview: captured.stream, encoding: encodingOf(candidate), facing });
      if (resized) {
        await candidate.handle.update(streamSettings(candidate)).catch(() => undefined);
      }
      return { ok: true };
    } finally {
      if (camera && running(candidate) && candidate.track === previousTrack) {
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
    const preset = presetOf(candidate.request.capabilities, next.resolution, next.frameRate);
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
    const before = {
      quality: candidate.quality,
      choice: candidate.choice,
      resolution: candidate.resolution,
      sourceSize: candidate.sourceSize,
      size: candidate.size,
      fps: candidate.fps,
      bitrateBps: candidate.bitrateBps,
    };
    const apply = async (
      quality: ShareQuality,
      choice: EncoderChoice,
      cap: Size,
      fps: number,
      bitrateBps: number,
    ) => {
      candidate.quality = quality;
      candidate.choice = choice;
      candidate.resolution = quality.resolution;
      candidate.track.contentHint = contentHintFor(quality.frameRate);
      // The capture is asked for the new size first: a larger cap needs a larger capture.
      await limitCapture(candidate.track, cap, fps);
      candidate.sourceSize = sizeOf(candidate.track, candidate.sourceSize);
      candidate.size = fitSize(candidate.sourceSize, cap);
      if (!running(candidate)) return;
      applyEncoderTargets(candidate, { bitrateBps, fps, size: candidate.size });
      update({ quality, encoding: encodingOf(candidate) });
    };
    try {
      await apply(
        next,
        preset.encoder,
        { width: preset.maxWidth, height: preset.maxHeight },
        preset.frameRate,
        preset.targetBps,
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

/** The size a camera is asked for: a sharp picture in an enlarged card, within the 720p preset. */
const CAMERA_IDEAL: Size = { width: 1_280, height: 720 };
/** The most frames a second a camera is asked for, the preset's own. */
const CAMERA_MAX_FPS = 30;
/** A camera's periodic keyframe: a viewer that lost a frame sees a whole picture within it. */
const CAMERA_KEYFRAME_INTERVAL_MS = 3_000;

/** `cap` turned to stand up when `source` is portrait, as a phone held upright sends. */
function upright(cap: Size, source: Size): Size {
  const portrait = source.height > source.width;
  const tall = cap.height > cap.width;
  return portrait === tall ? cap : { width: cap.height, height: cap.width };
}

/** The other camera; `null` (a screen) stays a screen. */
function flipped(facing: CameraFacing | null): CameraFacing | null {
  if (facing === null) return null;
  return facing === "user" ? "environment" : "user";
}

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

/** The controller's view of the real webview and bridge. */
function browserDependencies(track: MediaTrack): ShareControllerDependencies {
  return {
    arm: armScreenCapture,
    disarm: disarmScreenCapture,
    start: (settings, handlers, encoder) => startPublication(track, settings, handlers, encoder),
    getDisplayMedia: (options) => navigator.mediaDevices.getDisplayMedia(options),
    getUserMedia: (constraints) => navigator.mediaDevices.getUserMedia(constraints),
    readFrames: (track) => {
      const Processor = trackProcessorConstructor();
      return Processor === undefined ? cameraFrames(track) : new Processor({ track }).readable;
    },
    createEncoder: (handlers) => createEncodeClient(handlers),
    errorCode: commandErrorCode,
    setTimeout: (callback, ms) => window.setTimeout(callback, ms),
    clearTimeout: (timer) => window.clearTimeout(timer),
  };
}

/**
 * The app's one share controller: this webview's, or the native capture's where Rust captures
 * (macOS, `nativeShareController.ts`), as the capabilities a start is asked with say.
 */
/** The screen publisher: the webview's controller, with the native one on macOS. */
export function createScreenPublisher(): ShareController {
  return createRoutedShareController(
    createShareController("screen", browserDependencies("screen")),
    createNativeShareController(nativeShareDependencies()),
  );
}

/** The camera publisher: a second instance of the same controller, bound to its track. */
export function createCameraPublisher(): ShareController {
  return createShareController("camera", browserDependencies("camera"));
}
