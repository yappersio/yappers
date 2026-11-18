// The watch controller (T13, SS5; `docs/design/screen-share.md`, "Watching", "Decoding and
// display" and "Notices"): the viewer's side of a screen share in the webview, for the stream
// stage, the Watch buttons and the notices to drive and to show.
//
//   await watchController.watch(sharer);            // one click; a result, never a throw
//   watchController.subscribe(listener); watchController.getState()  // `useSyncExternalStore`
//   const release = watchController.holdStage();    // the stage shows; release when it goes
//   watchController.attachCanvas(canvas, state.session);
//   await watchController.stop();
//
// `watch` asks the sharer to send (`watchScreenShare`), and runs the chain: the stream's info
// configures the decode worker (`streamDecoder.ts`), each frame goes to it, and what the share
// tells its viewer is shown -- "Reconnecting" and "Catching up", and every reason a watch ended.
//
//   - Last click wins. A `watch` for another sharer stops the one before it, and one that is under
//     way answers `cancelled`; a `watch` for the sharer already watched (or being reached) is
//     nothing. `stop` cancels an attempt that is under way too.
//   - A sharer this device has no link to yet (a join a moment ago) refuses with
//     `screen_share_sharer_unreachable`; the attempt asks again for a few seconds before it gives
//     that answer.
//   - Every watch has a `session`: its decode worker draws to the canvas of that session, and a
//     canvas element can be handed to a worker once, so the stage brings a new canvas element for
//     each session and attaches it (`attachCanvas`). The controller gives the worker a canvas of
//     its own first, so a frame that arrives before the stage mounts is not lost; the worker keeps
//     that picture on the stage's canvas.
//   - The video runs only while a stage shows and the window is visible. Ten seconds without,
//     and the sharer is asked to stop sending video (`setVideo(false)`); it resumes at once, with
//     a keyframe, when a stage shows again.
//   - A watch that ends with `link_lost` while the sharer is still live is made again, once on
//     its own (owner decision): the person sees "Reconnecting" meanwhile. A second loss before a
//     picture was drawn again is not chased.
//   - A stream that ends (`stream_ended`, `not_live`) ends the watch; the call's media
//     (`callMediaRuntime`) watches the sharer's next screen within a minute on its own, so a
//     share that restarts keeps its viewers. A refusal as full waits for a click; a call's
//     cameras ask again on their own.
//   - A watch made again on its own first waits a random moment of up to 1.5 s, so the viewers
//     that lost a stream together do not all ask the sharer in the same instant.
//   - `state.ended` says why the last watch ended, until it is dismissed, the next watch starts or
//     a few seconds pass; a stop by the person and a call that ended are no news and leave it
//     `null`. `seq` grows with each, so a toast fires once.

import { commandErrorCode } from "../../bridge/backend";
import {
  getScreenShareState,
  getScreenShareStreamers,
  reportMediaError,
  reportPageMediaError,
  DEFAULT_WATCH_WANT, subscribe as subscribeStream,
  type MediaTrack,
  type ScreenShareCodec,
  type StreamInfo,
  type StreamPeer,
  type ViewerFrame,
  type ViewerNotice,
  type WatchEndReason,
  type WatchHandle,
  type WatchHandlers,
} from "../../bridge/screenShareBridge";

import { activeCallOwner } from "../calls/activeCallOwner";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

import { screenShareCapabilities } from "./capabilityProbe";
import type { DecodeFailure } from "./decodeRuntime";
import { createStreamDecoder, type StreamDecoder, type StreamDecoderHooks } from "./streamDecoder";
import { loadedStreamerChannels } from "./streamersStore";

export type WatchPhase = "idle" | "starting" | "watching";

/** Why a watch ended that the person is told; a stop by the person or a call that ended is not. */
export type WatchEndedReason = Exclude<WatchEndReason, "stopped" | "call_left"> | "decode_failed";

export interface WatchEnded {
  sharer: StreamPeer;
  reason: WatchEndedReason;
  /** Grows with each ending, so a notice for it shows once. */
  seq: number;
  /** View-only: a normal ending closes its stage while its existing notice can linger. */
  showStage?: boolean;
}

export function watchStageShown(state: Pick<WatchState,"phase"|"ended">): boolean {
  return state.phase !== "idle" || (state.ended !== null && state.ended.showStage !== false);
}

export interface WatchState {
  phase: WatchPhase;
  /** The publication this controller watches. */
  track: MediaTrack;
  sharer: StreamPeer | null;
  /** The watch's number: a new one needs a new canvas element. */
  session: number;
  info: StreamInfo | null;
  /** A picture was drawn since this watch began: until then the stage shows a spinner. */
  playing: boolean;
  /** The picture's size, once one is drawn. */
  size: { width: number; height: number } | null;
  /** A notice the stage tells: the link is being made again. */
  notice: ViewerNotice | null;
  /** The picture is catching up: the stage says nothing, the LIVE badge's dot is weak. */
  catchingUp: boolean;
  /** Whether the sharer sends video to this device now. */
  video: boolean;
  overloaded?: true;
  ended: WatchEnded | null;
}

/** Why a watch did not start. */
export type WatchFailure =
  /** Another watch or a stop took the place of this one, or this one was stopped. */
  | { reason: "cancelled" }
  | { reason: "backend"; code: string };

export type WatchResult = { ok: true } | ({ ok: false } & WatchFailure);

export interface WatchController {
  getState(): WatchState;
  subscribe(listener: () => void): () => void;
  watch(sharer: StreamPeer): Promise<WatchResult>;
  /** Stops watching, or takes back a watch that is under way. */
  stop(): Promise<void>;
  /** Waits for cancelled bridge opens to release their late handles. */
  drained(): Promise<void>;
  /** A stage shows: the video runs until the returned release runs and no other stage shows. */
  holdStage(): () => void;
  /** Whether a stage shows now, which tells a watch's ending itself. */
  stageShown(): boolean;
  /** Hands the worker of `session` the canvas the stage draws; an old session's is not used. */
  attachCanvas(canvas: HTMLCanvasElement, session: number): void;
  /** Forgets why the last watch ended. */
  dismissEnded(): void;
}

/** What the controller needs of the webview and the bridge, so a test can stand in for them. */
export interface WatchControllerDependencies {
  /** The publication this controller watches. */
  track: MediaTrack;
  /** The codecs this device decodes. */
  decoders(): Promise<readonly ScreenShareCodec[]>;
  /** The highest H.264 level this device decodes: `0` without H.264. */
  h264Level(): Promise<number>;
  /** Passed as it is: the bridge's handlers run only after the awaiting code had its turn. */
  watch(
    sharer: StreamPeer,
    decoders: readonly ScreenShareCodec[],
    h264Level: number,
    handlers: WatchHandlers,
  ): Promise<WatchHandle>;
  createDecoder(hooks: StreamDecoderHooks): StreamDecoder;
  createCanvas(): HTMLCanvasElement;
  /** Whether `sharer` is live in the call now, asked after a lost link. */
  isSharerLive(sharer: StreamPeer): Promise<boolean>;
  onCallChange(listener: () => void): () => void;
  /** The call this device is in now, `null` in none; another value is another call. */
  callKey(): string | null;
  windowVisible(): boolean;
  onWindowVisibility(listener: () => void): () => void;
  errorCode(error: unknown): string;
  now(): number;
  /** A random number in [0, 1). */
  random(): number;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
}

/** How long a hidden stage keeps the video going before the sharer is asked to stop sending it. */
export const HIDDEN_PAUSE_MS = 10_000;
/** How long a notice stays at least; it goes at the next keyframe after that. */
export const NOTICE_MIN_MS = 1_500;
/** How long a notice stays at most while frames arrive. */
export const NOTICE_MAX_MS = 4_000;
/** How long a reason a watch ended by stays in the state. */
export const ENDED_LINGER_MS = 8_000;
/** The normal ended view is brief; the restart listener remains separately alive. */
export const ENDED_STAGE_LINGER_MS = 1_500;
/** A sharer without a link yet is asked again this often, for this long. */
export const UNREACHABLE_RETRY_MS = 750;
export const UNREACHABLE_GIVE_UP_MS = 12_000;
/** A watch made again on its own first waits a random moment below this. */
export const REWATCH_JITTER_MS = 1_500;

const UNREACHABLE = "screen_share_sharer_unreachable";

const IDLE: WatchState = {
  phase: "idle",
  track: "screen",
  sharer: null,
  session: 0,
  info: null,
  playing: false,
  size: null,
  notice: null,
  catchingUp: false,
  video: true,
  overloaded: undefined,
  ended: null,
};

const CANCELLED: WatchResult = { ok: false, reason: "cancelled" };

/** Whether two peers are the same device. */
export function samePeer(left: StreamPeer, right: StreamPeer): boolean {
  return left.accountId === right.accountId && left.deviceId === right.deviceId;
}

/** Everything one watch holds while it runs. */
interface Session {
  id: number;
  sharer: StreamPeer;
  /** Made again on its own after a lost link. */
  auto: boolean;
  /** A picture was drawn. */
  healthy: boolean;
  /** The share the stream's info named, once it came. */
  generation: string | null;
  /** The watch is over: nothing of it is used any more. */
  over: boolean;
  decoder: StreamDecoder | null;
  handle: WatchHandle | null;
  canvases: Set<WeakRef<HTMLCanvasElement>>;
  call: string | null;
}

type Opened = "cancelled" | { ok: true } | { ok: false; code: string };

export function createWatchController(dependencies: WatchControllerDependencies): WatchController {
  let state: WatchState = IDLE;
  const listeners = new Set<() => void>();
  let current: Session | null = null;
  /** Grows with every `watch`, `stop` and automatic watch: an older attempt gives up at it. */
  let attempts = 0;
  const opens = new Set<Promise<Opened>>();
  const waits = new Map<number, () => void>();
  const waitFor = (ms: number) => new Promise<void>(resolve => {
    const timer = dependencies.setTimeout(() => { waits.delete(timer); resolve(); }, ms);
    waits.set(timer, resolve);
  });
  const cancelWaits = () => {
    for (const [timer, resolve] of waits) { dependencies.clearTimeout(timer); resolve(); }
    waits.clear();
  };
  let sessions = 0;
  let endedSeq = 0;
  let holds = 0;
  let windowVisible = true;
  let unwatchWindow: (() => void) | null = null;
  let pauseTimer: number | null = null;
  let endedTimer: number | null = null;
  let stageEndedTimer: number | null = null;
  let unwatchCall: (() => void) | null = null;
  let noticeAt = 0;

  const update = (change: Partial<WatchState>) => {
    state = { ...state, ...change };
    for (const listener of [...listeners]) listener();
  };

  const clearPauseTimer = () => {
    if (pauseTimer !== null) dependencies.clearTimeout(pauseTimer);
    pauseTimer = null;
  };

  const clearEndedTimer = () => {
    if (endedTimer !== null) dependencies.clearTimeout(endedTimer);
    endedTimer = null;
    if (stageEndedTimer !== null) dependencies.clearTimeout(stageEndedTimer);
    stageEndedTimer = null;
  };

  /** Video runs while a stage shows in a visible window; a hidden one pauses it after a while. */
  const syncVideo = () => {
    const session = current;
    if (session === null || session.over || session.handle === null) return;
    if (holds > 0 && windowVisible) {
      clearPauseTimer();
      if (!state.video) {
        update({ video: true });
        void session.handle.setWant(DEFAULT_WATCH_WANT).catch(() => undefined);
      }
      return;
    }
    if (!state.video || pauseTimer !== null) return;
    pauseTimer = dependencies.setTimeout(() => {
      pauseTimer = null;
      if (current !== session || session.over || (holds > 0 && windowVisible)) return;
      update({ video: false });
      void session.handle?.setWant({ ...DEFAULT_WATCH_WANT, encoding: null }).catch(() => undefined);
    }, HIDDEN_PAUSE_MS);
  };

  const watchWindow = () => {
    if (unwatchWindow !== null) return;
    unwatchWindow = dependencies.onWindowVisibility(() => {
      windowVisible = dependencies.windowVisible();
      syncVideo();
    });
    unwatchCall = dependencies.onCallChange(() => {
      if (current === null || dependencies.callKey() === current.call) return;
      const session = current;
      attempts += 1;
      cancelWaits();
      void endCurrent();
      finish(session.sharer, "call_left");
    });
    windowVisible = dependencies.windowVisible();
  };

  const unwatchWindowNow = () => {
    unwatchWindow?.();
    unwatchWindow = null;
    unwatchCall?.(); unwatchCall = null;
  };

  /** The session is done with: its worker, its timers and its window watch go. */
  const closeSession = (session: Session) => {
    session.over = true;
    // Stage canvases are imperative DOM children; never resize a transferred backing on main.
    for (const reference of session.canvases) reference.deref()?.remove();
    session.canvases.clear();
    session.decoder?.close();
    if (current === session) {
      current = null;
      clearPauseTimer();
      unwatchWindowNow();
    }
  };

  /** Ends the running watch on this side, and tells the share so if asked. */
  const endCurrent = async (): Promise<void> => {
    const session = current;
    if (session === null) return;
    closeSession(session);
    await session.handle?.stop().catch(() => undefined);
  };

  /** The watch ended; the person is told unless they ended it or the call went. */
  const finish = (sharer: StreamPeer, reason: WatchEndReason | "decode_failed") => {
    clearEndedTimer();
    if (reason === "stopped" || reason === "call_left") {
      update(IDLE);
      return;
    }
    endedSeq += 1;
    if (reason === "stream_ended" || reason === "not_live") {
      const seq = endedSeq;
      stageEndedTimer = dependencies.setTimeout(() => {
        stageEndedTimer = null;
        if (state.phase === "idle" && state.ended?.seq === seq) update({ended:{...state.ended,showStage:false}});
      }, ENDED_STAGE_LINGER_MS);
    }
    endedTimer = dependencies.setTimeout(() => {
      endedTimer = null;
      update({ ended: null });
    }, ENDED_LINGER_MS);
    update({ ...IDLE, ended: { sharer, reason, seq: endedSeq } });
  };

  const frameClearsNotice = (frame: ViewerFrame): boolean => {
    if (state.notice === null && !state.catchingUp) return false;
    const shown = dependencies.now() - noticeAt;
    return (frame.keyframe && shown >= NOTICE_MIN_MS) || shown >= NOTICE_MAX_MS;
  };

  const hooksOf = (session: Session): StreamDecoderHooks => ({
    onKeyframeNeeded: () => void session.handle?.requestKeyframe().catch(() => undefined),
    onQueue: (frames) => session.handle?.reportDecoder(frames),
    onOverload: () => { if (!session.over) update({ overloaded: true }); },
    onSize: (size) => {
      if (session.over) return;
      session.healthy = true;
      // The picture is back: the notice of a watch made again on its own has nothing to say.
      update({ playing: true, size, ...(session.auto ? { notice: null, catchingUp: false } : {}) });
    },
    onFailed: (failure: DecodeFailure) => {
      if (session.over) return;
      void reportMediaError({ source: "decoder", name: failure }).catch(() => undefined);
      const handle = session.handle;
      closeSession(session);
      void handle?.stop().catch(() => undefined);
      finish(session.sharer, failure === "unsupported" ? "unsupported_codec" : "decode_failed");
    },
  });

  const handlersOf = (session: Session): WatchHandlers => ({
    onInfo: (info) => {
      if (session.over) return;
      if (dependencies.callKey() !== session.call) { void session.handle?.stop().catch(()=>undefined);closeSession(session);finish(session.sharer,"call_left");return; }
      if (session.generation !== null && session.generation !== info.generation) return;
      session.generation = info.generation;
      session.decoder?.configure(info);
      update({ phase: "watching", sharer: session.sharer, session: session.id, info, ended: null });
    },
    onFrame: (frame) => {
      if (session.over) return;
      if (session.generation !== null && frame.generation.toString() !== session.generation) return;
      if (frameClearsNotice(frame)) update({ notice: null, catchingUp: false });
      session.decoder?.decode(frame);
    },
    onNotice: (notice) => {
      if (session.over) return;
      noticeAt = dependencies.now();
      update(notice === "catching_up" ? { catchingUp: true } : { notice });
    },
    onEnded: (reason) => {
      if (session.over) return;
      closeSession(session);
      // A lost link may only be a passing one: made again once, unless the last try never drew.
      const chased = !session.auto || session.healthy;
      if (reason === "link_lost" && chased) {
        void rewatch(session.sharer);
        return;
      }
      finish(session.sharer, reason);
    },
  });

  /** Asks the sharer to send once; a session comes of it or a refusal. */
  const openOnce = async (sharer: StreamPeer, attempt: number, auto: boolean,
    call: string | null): Promise<Opened> => {
    let decoders: readonly ScreenShareCodec[];
    let h264Level: number;
    try {
      [decoders, h264Level] = await Promise.all([
        dependencies.decoders(),
        dependencies.h264Level(),
      ]);
    } catch (error) {
      return { ok: false, code: dependencies.errorCode(error) };
    }
    if (attempt !== attempts) return "cancelled";
    if (dependencies.callKey() !== call) {
      clearEndedTimer();
      update(IDLE);
      return "cancelled";
    }
    sessions += 1;
    const session: Session = {
      id: sessions,
      sharer,
      auto,
      healthy: false,
      generation: null,
      over: false,
      decoder: null,
      handle: null,
      canvases: new Set(),
      call,
    };
    current = session;
    update({
      phase: "starting",
      track: dependencies.track,
      sharer,
      session: session.id,
      info: null,
      playing: false,
      size: null,
      notice: auto ? "reconnecting" : null,
      catchingUp: false,
      video: true,
      ended: null,
    });
    noticeAt = dependencies.now();
    let handle: WatchHandle;
    try {
      handle = await dependencies.watch(sharer, decoders, h264Level, handlersOf(session));
    } catch (error) {
      if (current === session) current = null;
      session.over = true;
      if (attempt !== attempts) return "cancelled";
      return { ok: false, code: dependencies.errorCode(error) };
    }
    if (attempt !== attempts || session.over || dependencies.callKey() !== session.call) {
      const callChanged=dependencies.callKey()!==session.call;
      closeSession(session);
      await handle.stop().catch(() => undefined);
      if(callChanged && attempt===attempts)finish(sharer,"call_left");
      return "cancelled";
    }
    // Same turn as the promise: the bridge's first handler call comes after it.
    session.handle = handle;
    try {
      session.decoder = dependencies.createDecoder(hooksOf(session));
      session.decoder.attachCanvas(dependencies.createCanvas());
      watchWindow();
      update({ phase: "watching" });
      syncVideo();
      return { ok: true };
    } catch (error) {
      reportPageMediaError("decoder", error);
      closeSession(session);
      await handle.stop().catch(() => undefined);
      return { ok: false, code: "screen_share_decode_failed" };
    }
  };

  const open = (...args: Parameters<typeof openOnce>): Promise<Opened> => {
    const pending = openOnce(...args);
    opens.add(pending);
    void pending.finally(() => opens.delete(pending)).catch(() => undefined);
    return pending;
  };

  /** `open`, asking again while the sharer has no link to this device yet. */
  const run = async (sharer: StreamPeer, attempt: number, auto: boolean): Promise<WatchResult> => {
    const startedAt = dependencies.now();
    const call = dependencies.callKey();
    for (;;) {
      if (attempt !== attempts) return CANCELLED;
      if (dependencies.callKey() !== call) {
        clearEndedTimer();
        update(IDLE);
        return CANCELLED;
      }
      const opened = await open(sharer, attempt, auto, call);
      if (opened === "cancelled" || attempt !== attempts) return CANCELLED;
      if (opened.ok) return { ok: true };
      if (opened.code === UNREACHABLE && dependencies.now() - startedAt < UNREACHABLE_GIVE_UP_MS) {
        await waitFor(UNREACHABLE_RETRY_MS);
        if (attempt !== attempts) return CANCELLED;
        continue;
      }
      if (auto) finish(sharer, "link_lost");
      else update(IDLE);
      return { ok: false, reason: "backend", code: opened.code };
    }
  };

  /** The link to the sharer was lost: watch again once, after a random moment, if still live. */
  const rewatch = async (sharer: StreamPeer): Promise<void> => {
    attempts += 1;
    cancelWaits();
    const attempt = attempts;
    const call=dependencies.callKey();
    update({ ...IDLE, track: dependencies.track, phase: "starting", sharer, notice: "reconnecting" });
    const wait = Math.floor(dependencies.random() * REWATCH_JITTER_MS);
    if (wait > 0) {
      await waitFor(wait);
      if (attempt !== attempts) return;
      if (dependencies.callKey()!==call){finish(sharer,"call_left");return;}
    }
    const live = await dependencies.isSharerLive(sharer).catch(() => false);
    if (attempt !== attempts) return;
    if (dependencies.callKey()!==call){finish(sharer,"call_left");return;}
    if (!live) {
      finish(sharer, "link_lost");
      return;
    }
    await run(sharer, attempt, true);
  };

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    async watch(sharer) {
      if (state.sharer !== null && samePeer(state.sharer, sharer) && state.phase !== "idle") {
        return { ok: true };
      }
      attempts += 1;
      cancelWaits();
      const attempt = attempts;
      const call = dependencies.callKey();
      clearEndedTimer();
      update({ ...IDLE, phase: "starting", sharer });
      await endCurrent();
      if (attempt !== attempts) return CANCELLED;
      if (dependencies.callKey() !== call) {
        update(IDLE);
        return CANCELLED;
      }
      return run(sharer, attempt, false);
    },
    async drained() { await Promise.all([...opens]); },
    async stop() {
      attempts += 1;
      cancelWaits();
      const attempt = attempts;
      clearEndedTimer();
      await endCurrent();
      if (attempt === attempts) update(IDLE);
    },
    holdStage() {
      holds += 1;
      syncVideo();
      let released = false;
      return () => {
        if (released) return;
        released = true;
        holds -= 1;
        syncVideo();
      };
    },
    stageShown: () => holds > 0,
    attachCanvas(canvas, session) {
      const running = current;
      if (running === null || running.over || running.id !== session) return;
      for (const reference of running.canvases) if (!reference.deref()?.isConnected) running.canvases.delete(reference);
      running.canvases.add(new WeakRef(canvas));
      running.decoder?.attachCanvas(canvas);
    },
    dismissEnded() {
      clearEndedTimer();
      update({ ended: null });
    },
  };
}

/**
 * Whether `sharer` is live in this device's call: the share's own state names the streams the
 * call's peers announced (a DM call, or a link that is up), and a Space voice channel's presence
 * names who is live there even before a link is.
 */
export async function isPeerLive(sharer: StreamPeer): Promise<boolean> {
  const state = await getScreenShareState().catch(() => null);
  if (state?.streams.some((stream) => samePeer(stream.sharer, sharer)) === true) return true;
  for (const channel of loadedStreamerChannels(sharer)) {
    const streamers = await getScreenShareStreamers(channel.spaceId, channel.channelId).catch(
      () => [],
    );
    if (streamers.some((streamer) => samePeer(streamer, sharer))) return true;
  }
  return false;
}

/** The call this device is in: a Space's voice channel or a DM call, `null` in none. */
function currentCallKey(): string | null {
  const owner = activeCallOwner(scopedVoiceStore.getState(), dmCallStore.getState());
  return owner?.kind === "scoped" ? `voice:${owner.channel.joinId}`
    : owner ? `dm:${owner.call.callId}` : null;
}

/** The controller's view of the real webview and bridge. */
function browserDependencies(track: MediaTrack): WatchControllerDependencies {
  return {
    track,
    decoders: async () => (await screenShareCapabilities.load()).decoders,
    h264Level: async () => (await screenShareCapabilities.load()).h264Level,
    watch: (peer, decoders, h264Level, handlers) =>
      subscribeStream(peer, track, DEFAULT_WATCH_WANT, decoders, h264Level, handlers),
    createDecoder: (hooks) => createStreamDecoder(hooks),
    createCanvas: () => document.createElement("canvas"),
    isSharerLive: isPeerLive,
    onCallChange(listener) {
      let before=currentCallKey();
      const changed=()=>{const next=currentCallKey();if(next!==before){before=next;listener();}};
      const stopVoice=scopedVoiceStore.subscribe(changed),stopDm=dmCallStore.subscribe(changed);
      return ()=>{stopVoice();stopDm();};
    },
    callKey: currentCallKey,
    windowVisible: () => document.visibilityState !== "hidden",
    onWindowVisibility(listener) {
      document.addEventListener("visibilitychange", listener);
      return () => document.removeEventListener("visibilitychange", listener);
    },
    errorCode: commandErrorCode,
    now: () => performance.now(),
    random: () => Math.random(),
    setTimeout: (callback, ms) => window.setTimeout(callback, ms),
    clearTimeout: (timer) => window.clearTimeout(timer),
  };
}

/** The app's one watch controller. */
export const watchController: WatchController = createWatchController(browserDependencies("screen"));

/** Uses the same decoder/retry lifecycle with an independent camera handle. */
export function createCameraWatchController(): WatchController {
  return createWatchController(browserDependencies("camera"));
}
