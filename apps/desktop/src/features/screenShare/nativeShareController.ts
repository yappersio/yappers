// The share controller of a native capture (T13, SS8; `docs/design/screen-share.md`, "Capture:
// webview or native"): on macOS the webview cannot capture the screen, so Rust captures, encodes
// and pushes the frames itself (`src-tauri/src/state/screen_share/native.rs`). This controller has
// the same face as the webview's (`shareController.ts`) for the Go Live modal and the live panel,
// and only drives Rust:
//
//   - `start` asks Rust to show the system's picker with the chosen kind preselected and to go live
//     with what is picked. A closed picker is `cancelled`; a capture macOS refuses for want of the
//     Screen Recording permission is `capture_denied`. A `stop` while the picker is open closes it,
//     and the start ends as `cancelled`.
//   - `changeSource` shows the picker again, `setQuality` and `setSound` start the capture over
//     with the new choice: Rust keeps the stream going and the viewers get a keyframe.
//   - The share's targets and keyframe requests reach the capture in Rust; here they only update
//     what the state says. A capture that stops on its own -- the shared window closed, the
//     system's "Stop sharing", a failure -- ends the share with that reason.
//   - The page has no MediaStream or encoder. A visible own tile requests
//     the committed source and, on Windows, a small GPU sample.
//   - A share's sound that hears nothing while other apps play is a `sound_blocked` notice: most
//     likely the System Audio Recording permission was refused or taken back.
//
// `createRoutedShareController` puts the two controllers behind the app's one `shareController`.

import { commandErrorCode } from "../../bridge/backend";
import {
  cancelNativeScreenSharePick,
  startNativeScreenShare,
  type CaptureEndReason,
  type NativeShareHandle,
  type NativeShareRequest,
  type ShareQuality,
  type SharerHandlers,
} from "../../bridge/screenShareBridge";

import { presetOf } from "./capabilityProbe";
import { closeNativeSourcePicker, pickNativeSource } from "./NativeSourcePicker";
import { nativePublishStats } from "./publishStats";
import { screenShareDraw } from "./shareDraw";
import { screenShareControl } from "./shareControl";
import type {
  BestFor,
  ShareController,
  ShareControllerState,
  ShareEndedReason,
  ShareFailure,
  ShareResult,
  StartRequest,
} from "./shareController";

/** What the controller needs of the bridge, so a test can stand in for it. */
export interface NativeShareDependencies {
  start(request: NativeShareRequest, handlers: SharerHandlers): Promise<NativeShareHandle>;
  /** Closes the system's picker, if one is open, as cancelled. */
  cancelPick(): Promise<void>;
  /**
   * The app's own picker for Change source (Windows): the chosen source's id, or `null` when it
   * was closed.
   */
  pickSource(surface: "monitor" | "window"): Promise<string | null>;
  /** Closes that picker, if open, as `null`: the share ended. */
  closePickSource(): void;
  errorCode(error: unknown): string;
}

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
  nativePreview: null,
  sourceRevision: 0,
  sound: false,
  soundAvailable: false,
  facing: null,
  bestFor: null,
};

/** Everything one native share holds while it runs. */
interface Session {
  request: StartRequest;
  quality: ShareQuality;
  sound: boolean;
  handle: NativeShareHandle | null;
  /** The share is over: nothing of it is used any more. */
  over: boolean;
  /** A change of source, quality or sound is in flight. */
  busy: boolean;
}

/** A refusal of Rust's native capture as a failure. */
function failureOf(code: string): ShareFailure {
  switch (code) {
    case "screen_share_capture_cancelled":
      return { reason: "cancelled" };
    case "screen_share_capture_denied":
      return { reason: "capture_denied" };
    case "screen_share_capture_failed":
      return { reason: "capture_failed", name: "NativeCapture" };
    default:
      return { reason: "backend", code };
  }
}

/** Why a share ends when its native capture stopped on its own. */
function endOf(reason: CaptureEndReason): ShareEndedReason {
  return reason === "failed" ? "capture_failed" : reason;
}

export function createNativeShareController(
  dependencies: NativeShareDependencies,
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

  const running = (candidate: Session) => session === candidate && !candidate.over;

  const failed = (error: unknown): ShareResult => ({
    ok: false,
    ...failureOf(dependencies.errorCode(error)),
  });

  /** Ends the share on this side, and if asked the share itself. */
  async function teardown(
    candidate: Session,
    reason: ShareEndedReason,
    stopBackend: boolean,
  ): Promise<void> {
    if (candidate.over) return;
    candidate.over = true;
    screenShareDraw.end();
    screenShareControl.end();
    // A Change source list open for this share goes with it.
    dependencies.closePickSource();
    const ended = reason === "stopped" ? null : { reason };
    const handle = stopBackend ? candidate.handle : null;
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

  const handlersOf = (candidate: Session): SharerHandlers => ({
    // Rust aims its own encoder at the targets and makes the keyframes.
    onTargets: () => undefined,
    onKeyframeWanted: () => undefined,
    onNotice: (kind) => {
      if (!running(candidate)) return;
      noticeSeq += 1;
      update({ notice: { kind, seq: noticeSeq } });
    },
    onViewers: (viewers) => {
      if (running(candidate)) update({ viewers });
    },
    // The host knows the captured monitor's place; a window's strokes stay on the viewers'
    // pictures.
    ...screenShareDraw.handlers(() => ({
      surface: candidate.request.surface === "window" ? "window" : "monitor",
      width: 0,
      height: 0,
      native: true,
    })),
    ...screenShareControl.handlers(() => ({
      surface: candidate.request.surface === "window" ? "window" : "monitor",
      width: 0,
      height: 0,
      native: true,
    })),
    onCaptureEnded: (reason) => void teardown(candidate, endOf(reason), true),
    onSoundBlocked: () => {
      if (!running(candidate)) return;
      noticeSeq += 1;
      update({ notice: { kind: "sound_blocked", seq: noticeSeq } });
    },
    onNativeStats: (stats) => {
      if (!running(candidate)) return;
      const preset = presetOf(
        candidate.request.capabilities,
        candidate.quality.resolution,
        candidate.quality.frameRate,
      );
      const asked = { width: preset?.maxWidth ?? 0, height: preset?.maxHeight ?? 0 };
      update({ stats: [nativePublishStats(stats, asked)] });
    },
    onEnded: (reason) => void teardown(candidate, reason, false),
  });

  const start = async (request: StartRequest): Promise<ShareResult> => {
    if (attempt !== null || session !== null) return { ok: false, reason: "busy" };
    // A video device never reaches here: the routed controller sends it to the page.
    const surface = request.surface === "window" ? "window" : "monitor";
    const quality = request.quality ?? {
      resolution: "p1080",
      frameRate: 30,
      bestFor: "motion",
    };
    const capabilities = request.capabilities;
    const preset = presetOf(capabilities, quality.resolution, quality.frameRate);
    if (!capabilities.native || preset === undefined || preset.encoder === null) {
      return { ok: false, reason: "unsupported" };
    }
    const current = { cancelRequested: false };
    attempt = current;
    const soundAvailable = request.soundAvailable === true;
    const candidate: Session = {
      request,
      quality,
      sound: soundAvailable && request.sound === true,
      handle: null,
      over: false,
      busy: false,
    };
    update({ ...IDLE, phase: "picking", surface, quality, bestFor: quality.bestFor });
    try {
      let handle: NativeShareHandle;
      try {
        handle = await dependencies.start(
          {
            surface,
            quality,
            sound: candidate.sound,
            ...(request.sourceId === undefined ? {} : { source: request.sourceId }),
          },
          handlersOf(candidate),
        );
      } catch (error) {
        update({ phase: "idle", surface: null, quality: null });
        return failed(error);
      }
      candidate.handle = handle;
      session = candidate;
      // The handlers above named the monitor before Rust knew it: now the capture runs, the host
      // can map control points to it. Without this a native share never offers control.
      if (running(candidate)) screenShareControl.retarget();
      if (current.cancelRequested) {
        await teardown(candidate, "stopped", true);
        return { ok: false, reason: "cancelled" };
      }
      if (candidate.over) return { ok: false, reason: "cancelled" };
      update({
        phase: "live",
        generation: handle.generation,
        nativePreview: request.sourceId === undefined ? "source" : "sample",
        sound: candidate.sound,
        soundAvailable,
      });
      return { ok: true };
    } finally {
      attempt = null;
    }
  };

  /** Runs `change` on the live share, one change at a time. */
  const change = async (
    run: (candidate: Session, handle: NativeShareHandle) => Promise<ShareResult>,
  ): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return { ok: false, reason: "busy" };
    }
    const handle = candidate.handle;
    if (handle === null) return { ok: false, reason: "busy" };
    candidate.busy = true;
    update({ changing: true });
    try {
      return await run(candidate, handle);
    } finally {
      candidate.busy = false;
      if (session === candidate) update({ changing: false });
    }
  };

  const changeSource = (): Promise<ShareResult> =>
    change(async (candidate, handle) => {
      // A share started from the app's own picker changes its source there too.
      let source: string | undefined;
      if (candidate.request.sourceId !== undefined) {
        const picked = await dependencies.pickSource(
          candidate.request.surface === "window" ? "window" : "monitor",
        );
        // Closed, or the share ended while the list was open: nothing changes.
        if (picked === null || !running(candidate)) return { ok: false, reason: "cancelled" };
        source = picked;
      }
      try {
        await handle.changeSource(source);
      } catch (error) {
        return failed(error);
      }
      if (!running(candidate)) return { ok: false, reason: "cancelled" };
      update({ sourceRevision: (state.sourceRevision ?? 0) + 1 });
      screenShareControl.retarget();
      return { ok: true };
    });

  const setQuality = (next: ShareQuality): Promise<ShareResult> => {
    const candidate = session;
    if (candidate !== null) {
      const preset = presetOf(candidate.request.capabilities, next.resolution, next.frameRate);
      if (preset === undefined || preset.encoder === null) {
        return Promise.resolve({ ok: false, reason: "unsupported" });
      }
      if (
        candidate.quality.resolution === next.resolution &&
        candidate.quality.frameRate === next.frameRate &&
        candidate.quality.bestFor === next.bestFor &&
        running(candidate)
      ) {
        return Promise.resolve({ ok: true });
      }
    }
    return change(async (current, handle) => {
      try {
        await handle.update({ quality: next, sound: current.sound });
      } catch (error) {
        return failed(error);
      }
      if (!running(current)) return { ok: false, reason: "cancelled" };
      current.quality = next;
      update({ quality: next, bestFor: next.bestFor });
      return { ok: true };
    });
  };

  const setBestFor = (bestFor: BestFor): Promise<ShareResult> => {
    const candidate = session;
    if (candidate === null || !running(candidate) || state.phase !== "live" || candidate.busy) {
      return Promise.resolve({ ok: false, reason: "busy" });
    }
    if (candidate.quality.bestFor === bestFor) return Promise.resolve({ ok: true });
    return change(async (current, handle) => {
      const quality = { ...current.quality, bestFor };
      try {
        await handle.update({ quality, sound: current.sound });
      } catch (error) {
        return failed(error);
      }
      if (!running(current)) return { ok: false, reason: "cancelled" };
      current.quality = quality;
      update({ quality, bestFor });
      return { ok: true };
    });
  };

  const setSound = (on: boolean): Promise<ShareResult> => {
    const candidate = session;
    if (candidate !== null && running(candidate) && state.phase === "live" && !candidate.busy) {
      if (!state.soundAvailable) return Promise.resolve({ ok: false, reason: "unsupported" });
      if (candidate.sound === on) return Promise.resolve({ ok: true });
    }
    return change(async (current, handle) => {
      update({ sound: on });
      try {
        await handle.update({ quality: current.quality, sound: on });
      } catch (error) {
        if (running(current)) update({ sound: current.sound });
        return failed(error);
      }
      if (!running(current)) return { ok: false, reason: "cancelled" };
      current.sound = on;
      return { ok: true };
    });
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
        // An open picker closes; one already answered leaves the start to stop what it began.
        await dependencies.cancelPick().catch(() => undefined);
        return;
      }
      if (session !== null) await teardown(session, "stopped", true);
    },
    dismissEnded() {
      update({ ended: null });
    },
  };
}

/** The native controller's view of the real bridge. */
export function nativeShareDependencies(): NativeShareDependencies {
  return {
    start: startNativeScreenShare,
    cancelPick: cancelNativeScreenSharePick,
    pickSource: pickNativeSource,
    closePickSource: closeNativeSourcePicker,
    errorCode: commandErrorCode,
  };
}

/**
 * One controller in front of the webview's and the native one: a start goes to the one its
 * capabilities name (`capabilities.native`), and everything else to the one that started last.
 * Only one shares at a time.
 */
/** Whether a native start failed in a way the page's capture may not (not a cancel or a refusal). */
function nativeCannotStart(result: ShareResult): boolean {
  if (result.ok) return false;
  return (
    result.reason === "capture_failed" ||
    (result.reason === "backend" && result.code === "screen_share_capture_unavailable")
  );
}

export function createRoutedShareController(
  webview: ShareController,
  native: ShareController,
): ShareController {
  let active = webview;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of [...listeners]) listener();
  };
  // Only the active controller's state shows; a change of the other is no harm to tell.
  webview.subscribe(notify);
  native.subscribe(notify);
  return {
    getState: () => active.getState(),
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    async start(request) {
      // A video device is the page's own capture, on macOS too: only a display is native.
      const chosen = request.capabilities.native && request.surface !== "device" ? native : webview;
      if (chosen !== active) {
        if (active.getState().phase !== "idle") return { ok: false, reason: "busy" };
        active = chosen;
        notify();
      }
      const result = await chosen.start(request);
      // A native capture that cannot start on this machine (Windows' own picker) gives way to the
      // page's capture: the platform's picker opens for the same kind of source.
      if (chosen === native && request.sourceId !== undefined && nativeCannotStart(result)) {
        const { sourceId: _sourceId, ...rest } = request;
        active = webview;
        notify();
        return webview.start({ ...rest, capabilities: { ...rest.capabilities, native: false } });
      }
      return result;
    },
    changeSource: () => active.changeSource(),
    setQuality: (quality) => active.setQuality(quality),
    setBestFor: (bestFor) => active.setBestFor(bestFor),
    setSound: (on) => active.setSound(on),
    stop: () => active.stop(),
    dismissEnded: () => active.dismissEnded(),
  };
}
