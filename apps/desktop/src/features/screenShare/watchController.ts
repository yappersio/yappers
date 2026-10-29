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
//   - A stream that ends (`stream_ended`, `not_live`) is watched again on its own when the same
//     sharer announces a new one within a minute (owner decision 2026-10-03): a share that
//     restarts keeps its viewers. Another sharer, a longer gap, a watch of another stream, a stop,
//     the stage closed or the call left (or handed media to another call) takes that back. A
//     refusal as full waits for a click; a call's cameras ask again on their own
//     (`callMediaRuntime`).
//   - A watch made again on its own first waits a random moment of up to 1.5 s, so the viewers
//     that lost a stream together do not all ask the sharer in the same instant.
//   - `state.ended` says why the last watch ended, until it is dismissed, the next watch starts or
//     a few seconds pass; a stop by the person and a call that ended are no news and leave it
//     `null`. `seq` grows with each, so a toast fires once.

import { commandErrorCode } from "../../bridge/backend";
import {
  getScreenShareState,
  getScreenShareStreamers,
  watchScreenShare,
  type AnnouncedStream,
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
import { screenShareStore } from "./screenShareStore";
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
  sharer: StreamPeer | null;
  /** The watch's number: a new one needs a new canvas element. */
  session: number;
  info: StreamInfo | null;
  /** A picture was drawn since this watch began: until then the stage shows a spinner. */
  playing: boolean;
  /** The picture's size, once one is drawn. */
  size: { width: number; height: number } | null;
  notice: ViewerNotice | null;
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
  /** The codecs this device decodes. */
  decoders(): Promise<readonly ScreenShareCodec[]>;
  /** Passed as it is: the bridge's handlers run only after the awaiting code had its turn. */
  watch(
    sharer: StreamPeer,
    decoders: readonly ScreenShareCodec[],
    handlers: WatchHandlers,
  ): Promise<WatchHandle>;
  createDecoder(hooks: StreamDecoderHooks): StreamDecoder;
  createCanvas(): HTMLCanvasElement;
  /** Whether `sharer` is live in the call now, asked after a lost link. */
  isSharerLive(sharer: StreamPeer): Promise<boolean>;
  /** The streams the call's peers announced now. */
  streams(): readonly AnnouncedStream[];
  onStreams(listener: () => void): () => void;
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
/** How long after a stream ended a new one of the same sharer is watched again on its own. */
export const RESTART_WAIT_MS = 60_000;

const UNREACHABLE = "screen_share_sharer_unreachable";

const IDLE: WatchState = {
  phase: "idle",
  sharer: null,
  session: 0,
  info: null,
  playing: false,
  size: null,
  notice: null,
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
  restartOld: readonly string[] | null;
  call: string | null;
  announcedAtStart: readonly string[];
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
  /** Waiting for a stream that ended to start again, while it may. */
  let restartWait: { timer: number; unsubscribe: () => void } | null = null;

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
        void session.handle.setVideo(true).catch(() => undefined);
      }
      return;
    }
    if (!state.video || pauseTimer !== null) return;
    pauseTimer = dependencies.setTimeout(() => {
      pauseTimer = null;
      if (current !== session || session.over || (holds > 0 && windowVisible)) return;
      update({ video: false });
      void session.handle?.setVideo(false).catch(() => undefined);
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
      endRestartWait();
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

  const endRestartWait = () => {
    if (restartWait === null) return;
    dependencies.clearTimeout(restartWait.timer);
    restartWait.unsubscribe();
    restartWait = null;
  };

  /**
   * The stream of `sharer` this device watched ended: a new one the sharer announces in the same
   * call within `RESTART_WAIT_MS` is watched again on its own. `generation` is the share that
   * ended; unknown, every share the sharer announces now counts as the old one.
   */
  const awaitRestart = (sharer: StreamPeer, generation: string | null, announcedAtStart:readonly string[]) => {
    endRestartWait();
    const announced = (stream: AnnouncedStream) => samePeer(stream.sharer, sharer);
    const old =
      generation !== null
        ? [generation]
        : [...new Set([...announcedAtStart, ...dependencies.streams().filter(announced).map(stream=>stream.info.generation)])];
    // Without any old identity, an announcement cannot prove a different generation.
    if(old.length===0)return;
    const call = dependencies.callKey();
    const check = () => {
      if (dependencies.callKey() !== call) {
        endRestartWait();
        clearEndedTimer();update(IDLE);
        return;
      }
      const restarted = dependencies
        .streams()
        .some((stream) => announced(stream) && !old.includes(stream.info.generation));
      if (!restarted) return;
      endRestartWait();
      clearEndedTimer();
      update({ended:null});
      void rewatch(sharer, old);
    };
    restartWait = {
      timer: dependencies.setTimeout(endRestartWait, RESTART_WAIT_MS),
      unsubscribe: (() => {
        const stopStreams=dependencies.onStreams(check),stopCall=dependencies.onCallChange(check);
        return ()=>{stopStreams();stopCall();};
      })(),
    };
    check();
  };

  const frameClearsNotice = (frame: ViewerFrame): boolean => {
    if (state.notice === null) return false;
    const shown = dependencies.now() - noticeAt;
    return (frame.keyframe && shown >= NOTICE_MIN_MS) || shown >= NOTICE_MAX_MS;
  };

  const hooksOf = (session: Session): StreamDecoderHooks => ({
    onKeyframeNeeded: () => void session.handle?.requestKeyframe().catch(() => undefined),
    onQueue: (frames) => session.handle?.reportDecoderQueue(frames),
    onOverload: () => { if (!session.over) update({ overloaded: true }); },
    onSize: (size) => {
      if (session.over) return;
      if (session.restartOld !== null && session.generation === null) return;
      session.healthy = true;
      // The picture is back: the notice of a watch made again on its own has nothing to say.
      update({ playing: true, size, ...(session.auto ? { notice: null } : {}) });
    },
    onFailed: (failure: DecodeFailure) => {
      if (session.over) return;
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
      const firstInfo=session.generation===null;
      if (session.restartOld !== null && (session.restartOld.includes(info.generation) ||
        !dependencies.streams().some(stream=>samePeer(stream.sharer,session.sharer)&&stream.info.generation===info.generation))) return;
      session.generation = info.generation;
      session.decoder?.configure(info);
      update({phase:"watching",sharer:session.sharer,session:session.id,info,ended:null,
        ...(session.restartOld!==null&&firstInfo?{playing:false,size:null,notice:"reconnecting" as const}:{} )});
    },
    onFrame: (frame) => {
      if (session.over) return;
      if (session.restartOld !== null && session.generation === null) return;
      if (session.generation !== null && frame.generation.toString() !== session.generation) return;
      if (frameClearsNotice(frame)) update({ notice: null });
      session.decoder?.decode(frame);
    },
    onNotice: (notice) => {
      if (session.over) return;
      noticeAt = dependencies.now();
      update({ notice });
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
      const endedAttempt = attempts;
      finish(session.sharer, reason);
      // The share may start again: its new stream is watched on its own, as a lost link is.
      if (endedAttempt === attempts && chased &&
        (reason === "stream_ended" || reason === "not_live")) {
        awaitRestart(session.sharer, session.generation, session.announcedAtStart);
      }
    },
  });

  /** Asks the sharer to send once; a session comes of it or a refusal. */
  const openOnce = async (sharer: StreamPeer, attempt: number, auto: boolean,
    restartOld: readonly string[] | null, call: string | null): Promise<Opened> => {
    let decoders: readonly ScreenShareCodec[];
    try {
      decoders = await dependencies.decoders();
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
      canvases:new Set(),restartOld,call,
      announcedAtStart:dependencies.streams().filter(stream=>samePeer(stream.sharer,sharer)).map(stream=>stream.info.generation),
    };
    current = session;
    if (restartOld === null) update({
      phase: "starting",
      sharer,
      session: session.id,
      info: null,
      playing: false,
      size: null,
      notice: auto ? "reconnecting" : null,
      video: true,
      ended: null,
    });
    noticeAt = dependencies.now();
    let handle: WatchHandle;
    try {
      handle = await dependencies.watch(sharer, decoders, handlersOf(session));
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
      if (restartOld === null) update({ phase: "watching" });
      syncVideo();
      return { ok: true };
    } catch (error) {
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
  const run = async (sharer: StreamPeer, attempt: number, auto: boolean, restartOld:readonly string[]|null=null): Promise<WatchResult> => {
    const startedAt = dependencies.now();
    const call = dependencies.callKey();
    for (;;) {
      if (attempt !== attempts) return CANCELLED;
      if (dependencies.callKey() !== call) {
        clearEndedTimer();
        update(IDLE);
        return CANCELLED;
      }
      const opened = await open(sharer, attempt, auto, restartOld, call);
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

  /**
   * The link to the sharer was lost, or its share started again: watch again once, after a random
   * moment, if the sharer is still live.
   */
  const rewatch = async (sharer: StreamPeer, restartOld:readonly string[]|null=null): Promise<void> => {
    attempts += 1;
    cancelWaits();
    const attempt = attempts;
    const call=dependencies.callKey();
    if (restartOld === null) update({ ...IDLE, phase: "starting", sharer, notice: "reconnecting" });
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
    await run(sharer, attempt, true, restartOld);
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
      endRestartWait();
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
      endRestartWait();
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
      endRestartWait();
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
function browserDependencies(camera = false): WatchControllerDependencies {
  return {
    decoders: async () => (await screenShareCapabilities.load()).decoders,
    watch: (peer, decoders, handlers) => watchScreenShare(peer, decoders, handlers, camera),
    createDecoder: (hooks) => createStreamDecoder(hooks),
    createCanvas: () => document.createElement("canvas"),
    isSharerLive: isPeerLive,
    streams: () => screenShareStore.getState().state.streams,
    onStreams: (listener) => screenShareStore.subscribe(() => listener()),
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
export const watchController: WatchController = createWatchController(browserDependencies());

/** Uses the same decoder/retry lifecycle with an independent camera handle. */
export function createCameraWatchController(): WatchController {
  return createWatchController(browserDependencies(true));
}
