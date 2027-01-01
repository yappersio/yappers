// The subscription registry (M6; design 4.1, 4.7, 4.11): the viewer's side of every remote media
// track in the webview. It replaces the one screen watch controller and the camera controller
// factories: an entry per `(peer, track)` has its own phase, stream info, ask, decoder and kept
// canvas, and starting, stopping or failing one entry touches no other entry.
//
//   mediaRegistry.want(mediaKey(peer, "screen"), { encoding: 0, maxTemporal: 1, maxHeight: 0 });
//   mediaRegistry.getState(key)  /  mediaRegistry.subscribe(listener)  // useSyncExternalStore
//   mediaRegistry.holdStage(key)                                      // a tile shows
//   const canvas = mediaRegistry.canvasOf(key);                       // the kept picture
//   await mediaRegistry.want(key, null);                              // unsubscribes
//   await mediaRegistry.stopAll();
//
// `want` asks the sharer to send (`subscribe` in `screenShareBridge.ts`) and runs the chain: the
// stream's info configures the decode worker (`streamDecoder.ts`), each frame goes to it, and what
// the share tells its viewer is shown -- "Reconnecting", "Catching up", and every reason a watch
// ended.
//
//   - Last ask wins, per entry. A new encoding or limit is `setWant` on the same subscription; a
//     stop (`null`) ends it. A watch for another peer never touches this one.
//   - The canvas of an entry is kept by key (`keptElement`), so a layout change, a page turn or a
//     move between hosts never detaches a picture (#189). A new watch gets a new element.
//   - A sharer this device has no link to yet refuses `screen_share_sharer_unreachable`; the entry
//     asks again for a few seconds before it gives up.
//   - The video runs only while a stage holds the entry and the window is visible. Ten seconds
//     without, and the sharer is asked to stop sending video (`setWant(encoding: null)`); it
//     resumes at once, with a keyframe, when a stage holds it again.
//   - A watch that ends with `link_lost` while the sharer is still live is made again once on its
//     own after a random moment of up to 1.5 s; a second loss before a picture was drawn again is
//     not chased. A `full` refusal asks again after 5, 10 and 20 seconds.
//     The tile keeps the reason until another attempt or a stop.
//   - A screen that ended (`stream_ended`, `not_live`) and starts again within `RESTART_WAIT_MS` is
//     watched again on its own, after that random moment.
//   - A picture that stands still while the sharer goes on is brought back on its own
//     (`freezeWatchdog.ts`): a keyframe, another, then the watch is made again as showing the window
//     again would. Each freeze, request, decoder failure and new watch is counted into the 10 s
//     `media: stats` line, and a freeze's start and end are written as they happen.
//   - A notice ("Reconnecting" / "Catching up") stays at least `NOTICE_MIN_MS` and goes at the
//     next keyframe after that, or at `NOTICE_MAX_MS`. A normal ending stays `ENDED_LINGER_MS`;
//     a stop by the person and a call that ended are no news and leave it `null`.
//   - Every subscribe sends this device's decoders and its highest H.264 level.

import { commandErrorCode } from "../../bridge/backend";
import {
  getScreenShareState,
  getScreenShareStreamers,
  reportMediaError,
  reportPageMediaError,
  reportMediaStats,
  DEFAULT_WATCH_WANT, subscribe as subscribeStream,
  type ControlInputEvent,
  type MediaStats,
  type MediaTrack,
  type ScreenShareCodec,
  type StrokeBatch,
  type StreamInfo,
  type StreamPeer,
  type SubscriptionStatus,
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
import { fullRetryDelay } from "../calls/callMediaModel";
import type { DecodeFailure } from "./decodeRuntime";
import {
  createFreezeWatchdog,
  FREEZE_TICK_MS,
  MAX_FREEZE_REWATCHES,
  REWATCH_WINDOW_MS,
  type FreezeWatchdog,
} from "./freezeWatchdog";
import {
  createDecodeHost,
  type DecodeHost,
  type StreamDecoder,
  type StreamDecoderHooks,
} from "./streamDecoder";
import { loadedStreamerChannels } from "./streamersStore";
import { controls } from "./controlStore";
import { draws } from "./drawStore";

export type MediaPhase = "idle" | "starting" | "watching";

/** What a subscription asks for. `encoding` `0` is main, `1` a camera's low picture. */
export interface MediaAsk {
  encoding: 0 | 1;
  maxTemporal: number;
  maxHeight: number;
}

/** Why a watch ended that the person is told; a stop by the person or a call that ended is not. */
export type MediaEndedReason = Exclude<WatchEndReason, "stopped" | "call_left"> | "decode_failed";

export interface MediaEnded {
  peer: StreamPeer;
  track: MediaTrack;
  reason: MediaEndedReason;
  /** Grows with each ending, so a notice for it shows once. */
  seq: number;
  /** View-only: a normal ending closes its stage while its existing notice can linger. */
  showStage?: boolean;
  /** The watch never began, and whoever asked already had the answer: no second notice. */
  quiet?: boolean;
}

/** One subscription's state, as `useSyncExternalStore` reads it. */
export interface MediaEntryState {
  key: string;
  peer: StreamPeer | null;
  track: MediaTrack;
  phase: MediaPhase;
  /** The watch's number: a new one needs a new canvas element. */
  session: number;
  /** Grows when a restarted worker swaps the canvas element. */
  canvasVersion: number;
  info: StreamInfo | null;
  /** A picture was drawn since this watch began: until then the tile shows a spinner. */
  playing: boolean;
  /** The picture's size, once one is drawn. */
  size: { width: number; height: number } | null;
  /** A notice the tile tells: the link is being made again, the picture is catching up. */
  notice: ViewerNotice | null;
  catchingUp: boolean;
  /** Whether the sharer sends video to this device now. */
  video: boolean;
  overloaded?: true;
  ended: MediaEnded | null;
  /** The last 10 s of this subscription; `null` until the first window closes. */
  stats: ViewerStats | null;
}

/** The viewer's numbers for one 10 s window (M6; design 4.13, MD-14). */
export interface ViewerStats {
  receivedFps: number;
  decodedFps: number;
  /** Approximate end-to-end delay in milliseconds, `null` when no frame could be timed. */
  delayMs: number | null;
  frozenMs: number;
  frozenCount: number;
  path: "direct" | "relay" | "unknown" | null;
  /** The publisher hop's round trip, when the host measured one. */
  rttMs: number | null;
}

/** Why a watch did not start. */
export type MediaWantResult =
  | { ok: true }
  | { ok: false; reason: "cancelled" }
  | { ok: false; reason: "backend"; code: string };

export interface MediaRegistry {
  /** Asks one entry for an encoding, or stops it with `null`. */
  want(key: string, ask: MediaAsk | null, options?: { generation?: string | null; retry?: boolean }): Promise<MediaWantResult>;
  /** A peer's and track's key: `peerKey` plus the track. */
  getState(key: string): MediaEntryState;
  /** Every entry's state, for the badges and the notice desk. */
  states(): readonly MediaEntryState[];
  /** Grows with every change: `useSyncExternalStore`'s snapshot. */
  version(): number;
  subscribe(listener: () => void): () => void;
  /** The kept canvas of an entry, made with the watch; `null` when it has none. */
  canvasOf(key: string): HTMLCanvasElement | null;
  /** A stage shows an entry: its video runs until the returned release runs and no other does. */
  holdStage(key: string): () => void;
  /** Whether any stage holds `key` now. */
  stageShown(key: string): boolean;
  /** Ends every subscription; a stop by the person is no news. */
  stopAll(): Promise<void>;
  /**
   * Asks the publisher of `key`'s screen whether this device may draw on it (`drawStore.ts`
   * follows the answer). Refused with the host's code, `screen_share_draw_too_soon` among them.
   */
  requestDraw(key: string): Promise<void>;
  /** One batch of a stroke this device draws on `key`'s screen; nothing without a watch. */
  sendStroke(key: string, batch: StrokeBatch): void;
  /** Asks the publisher of `key`'s screen whether this device may control it. */
  requestControl(key: string): Promise<void>;
  /** One batch of this device's input while it controls `key`'s screen. */
  sendControlInput(key: string, events: readonly ControlInputEvent[]): void;
  /** Gives control of `key`'s screen back. */
  releaseControl(key: string): Promise<void>;
}

/** What the registry needs of the webview and the bridge, so a test can stand in for them. */
export interface MediaRegistryDependencies {
  decoders(): Promise<readonly ScreenShareCodec[]>;
  h264Level(): Promise<number>;
  subscribe(
    peer: StreamPeer,
    track: MediaTrack,
    ask: MediaAsk,
    decoders: readonly ScreenShareCodec[],
    h264Level: number,
    handlers: WatchHandlers,
  ): Promise<WatchHandle>;
  createDecoderHost(name?: string): DecodeHost;
  createCanvas(): HTMLCanvasElement;
  /** Whether `peer` is live in the call now, asked after a lost link. */
  isSharerLive(peer: StreamPeer): Promise<boolean>;
  onCallChange(listener: () => void): () => void;
  /** The call this device is in now, `null` in none; another value is another call. */
  callKey(): string | null;
  windowVisible(): boolean;
  onWindowVisibility(listener: () => void): () => void;
  errorCode(error: unknown): string;
  /** Writes one 10 s line; `reportMediaStats` in production. */
  reportStats?(stats: MediaStats): Promise<void>;
  /** Writes a freeze's start, end or new watch as one short token and code. */
  reportTrouble?(name: string, code: string): Promise<void>;
  now(): number;
  random(): number;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
}

/** How long a hidden stage keeps the video going before the sharer is asked to stop sending it. */
export const HIDDEN_PAUSE_MS = 10_000;
/** How long a new watch waits for its first picture before taking the retry path. */
export const FIRST_PICTURE_TIMEOUT_MS = 10_000;
/** How long a notice stays at least; it goes at the next keyframe after that. */
export const NOTICE_MIN_MS = 1_500;
/** How long a notice stays at most while frames arrive. */
export const NOTICE_MAX_MS = 4_000;
/** How long a normal ending stays in the state. */
export const ENDED_LINGER_MS = 8_000;
/** The normal ended view is brief; the restart listener remains separately alive. */
export const ENDED_STAGE_LINGER_MS = 1_500;
/** A sharer without a link yet is asked again this often, for this long. */
export const UNREACHABLE_RETRY_MS = 750;
export const UNREACHABLE_GIVE_UP_MS = 12_000;
/** A watch made again on its own first waits a random moment below this. */
export const REWATCH_JITTER_MS = 1_500;
/** How long after a screen ended its next share is watched again on its own. */
export const RESTART_WAIT_MS = 60_000;
/** Every this long, one subscription's numbers are sent and put in its state. */
export const STATS_INTERVAL_MS = 10_000;
/** A frame's capture time further than this from now is a clock mismatch, not a delay. */
export const MAX_DELAY_US = 5_000_000;

const UNREACHABLE = "screen_share_sharer_unreachable";
/** The host still holds this entry's last watch: its stop is on the way. */
const STILL_WATCHING = "screen_share_already_watching";
/** How often and how long a watch asks again behind its own last one's stop. */
export const STILL_WATCHING_RETRY_MS = 250;
export const STILL_WATCHING_GIVE_UP_MS = 5_000;
/** How long a watch made again waits for the host to let the last one go. */
export const RELEASE_WAIT_MS = 2_000;
/** The host knows no such watch: it ended there without this page hearing it. */
const NOT_WATCHING = "screen_share_not_watching";

/** A peer's and track's key: `peerKey` plus the track. */
export function mediaKey(peer: StreamPeer, track: MediaTrack): string {
  return `${peer.accountId}:${peer.deviceId}:${track}`;
}

/** The peer and track of a media key, `null` when it names none. */
export function parseMediaKey(key: string): { peer: StreamPeer; track: MediaTrack } | null {
  const parts = key.split(":");
  const track = parts.pop();
  if (track !== "camera" && track !== "screen") return null;
  const deviceId = parts.pop();
  const accountId = parts.join(":");
  if (deviceId === undefined || accountId === "") return null;
  return { peer: { accountId, deviceId }, track };
}

const NO_STATE: MediaEntryState = {
  key: "",
  peer: null,
  track: "screen",
  phase: "idle",
  session: 0,
  canvasVersion: 0,
  info: null,
  playing: false,
  size: null,
  notice: null,
  catchingUp: false,
  video: true,
  overloaded: undefined,
  ended: null,
  stats: null,
};

interface StatsWindow {
  startedAt: number;
  received: number;
  decoded: number;
  delayUs: number;
  delays: number;
  keyframesAsked: number;
  keyframesAnswered: number;
  keyframeWaitMs: number;
  decoderErrors: number;
  droppedDecode: number;
  droppedBatches: number;
  rewatches: number;
}

interface Entry {
  state: MediaEntryState;
  ask: MediaAsk | null;
  wanted: boolean;
  handle: WatchHandle | null;
  decoder: StreamDecoder | null;
  host: DecodeHost | null;
  /** The encoding the current decoder plays (the publisher may serve another than the ask). */
  decoderEncoding: number;
  canvas: HTMLCanvasElement | null;
  /** The session `canvas` belongs to; a new watch is a new element. */
  canvasSession: number;
  /**
   * The last watch's number. An ending resets the state's `session` to 0, so a new watch counts
   * from here: it never takes the kept canvas of an earlier one, whose control a worker holds.
   */
  sessions: number;
  /** A fallback canvas waiting for the first frame of a moved picture. */
  pendingCanvas: HTMLCanvasElement | null;
  holds: number;
  attempt: number;
  hiddenTimer: number | null;
  firstPictureTimer: number | null;
  endedTimer: number | null;
  stageTimer: number | null;
  retryTimer: number | null;
  finishWait: (() => void) | null;
  noticeAt: number;
  /** A notice whose cause is over, shown for the rest of its least time. */
  noticeTimer: number | null;
  fullDelay: number | null;
  auto: boolean;
  healthy: boolean;
  call: string | null;
  announced: string | null;
  generation: string | null;
  /** A screen that ended may start again within the minute. */
  restart: { until: number; at: number | null; timer: number | null } | null;
  stats: StatsWindow;
  statsTimer: number | null;
  statsBusy: boolean;
  /** Pictures the current decoder drew, as its worker counts them. */
  drawn: number;
  /** The first keyframe request no keyframe answered yet. */
  keyframeAskedAt: number | null;
  freeze: FreezeWatchdog;
  freezeTimer: number | null;
  /** When watches were made again because the picture stood still, the newest last. */
  rewatches: number[];
}

type Opened = "cancelled" | { ok: true } | { ok: false; code: string };

function newStats(now: number): StatsWindow {
  return {
    startedAt: now,
    received: 0,
    decoded: 0,
    delayUs: 0,
    delays: 0,
    keyframesAsked: 0,
    keyframesAnswered: 0,
    keyframeWaitMs: 0,
    decoderErrors: 0,
    droppedDecode: 0,
    droppedBatches: 0,
    rewatches: 0,
  };
}

export function createMediaRegistry(
  dependencies: MediaRegistryDependencies,
): MediaRegistry {
  const entries = new Map<string, Entry>();
  /** Stable idle states for keys nobody subscribed to: `useSyncExternalStore` needs one object. */
  const idles = new Map<string, MediaEntryState>();
  const listeners = new Set<() => void>();
  let endedSeq = 0;
  let version = 0;
  let windowVisible = true;
  let unwatchWindow: (() => void) | null = null;
  let unwatchCall: (() => void) | null = null;
  /** One worker for every `low` camera picture (MD-05); it ends with its last decoder. */
  let lowHost: DecodeHost | null = null;
  let lowDecoders = 0;

  const notify = () => {
    version += 1;
    for (const listener of [...listeners]) listener();
  };

  const update = (entry: Entry, change: Partial<MediaEntryState>) => {
    entry.state = { ...entry.state, ...change };
    notify();
  };

  const idle = (key: string, peer: StreamPeer | null, track: MediaTrack): MediaEntryState => ({
    ...NO_STATE, key, peer, track,
  });

  const clearTimer = (timer: number | null): null => {
    if (timer !== null) dependencies.clearTimeout(timer);
    return null;
  };

  const reportStatsLine = dependencies.reportStats ?? reportMediaStats;
  const reportTrouble = dependencies.reportTrouble ?? ((name: string, code: string) =>
    reportMediaError({ source: "decoder", name, code }));
  /** One freeze event in the lifecycle log, with its track. */
  const trouble = (entry: Entry, name: string, code: string) =>
    void reportTrouble(name, `${entry.state.track}-${code}`).catch(() => undefined);

  const stopStats = (entry: Entry) => {
    entry.statsTimer = clearTimer(entry.statsTimer);
    entry.freezeTimer = clearTimer(entry.freezeTimer);
  };

  const clearHidden = (entry: Entry) => {
    entry.hiddenTimer = clearTimer(entry.hiddenTimer);
  };

  const clearFirstPicture = (entry: Entry) => {
    entry.firstPictureTimer = clearTimer(entry.firstPictureTimer);
  };

  const clearRetry = (entry: Entry) => {
    entry.retryTimer = clearTimer(entry.retryTimer);
    entry.finishWait?.();
    entry.finishWait = null;
  };

  const clearEnded = (entry: Entry) => {
    entry.endedTimer = clearTimer(entry.endedTimer);
    entry.stageTimer = clearTimer(entry.stageTimer);
  };

  const clearRestart = (entry: Entry) => {
    if (entry.restart?.timer != null) dependencies.clearTimeout(entry.restart.timer);
    entry.restart = null;
  };

  /** The canvas of this watch, kept by key; a new watch is a new element. */
  const canvasFor = (entry: Entry): HTMLCanvasElement => {
    if (entry.canvas !== null && entry.canvasSession === entry.state.session) return entry.canvas;
    releaseCanvas(entry);
    const canvas = dependencies.createCanvas();
    entry.canvas = canvas;
    entry.canvasSession = entry.state.session;
    return canvas;
  };

  const closeDecoder = (entry: Entry) => {
    entry.decoder?.close();
    entry.decoder = null;
    const host = entry.host;
    entry.host = null;
    if (host === null) return;
    if (host === lowHost) {
      lowDecoders = Math.max(0, lowDecoders - 1);
      if (lowDecoders === 0) {
        lowHost.close();
        lowHost = null;
      }
      return;
    }
    host.close();
  };

  const releaseCanvas = (entry: Entry) => {
    entry.canvas?.remove();
    entry.canvas = null;
    entry.pendingCanvas?.remove();
    entry.pendingCanvas = null;
  };

  /** Ends the entry's session; resolves once the host let its watch go. */
  const closeSession = (entry: Entry): Promise<void> => {
    draws.watchEnded(entry.state.key);
    controls.watchEnded(entry.state.key);
    clearHidden(entry);
    clearFirstPicture(entry);
    stopStats(entry);
    entry.noticeTimer = clearTimer(entry.noticeTimer);
    const handle = entry.handle;
    if (handle !== null) {
      // A watch that ends inside a window still says what it counted, its last freeze included.
      const finished = finishStats(entry, null, null);
      const { viewer, window } = finished;
      const counted = window.received + window.decoded + window.keyframesAsked +
        window.decoderErrors + window.droppedDecode + window.droppedBatches + window.rewatches +
        viewer.frozenCount + viewer.frozenMs;
      if (counted > 0) sendStats(entry, finished);
    }
    closeDecoder(entry);
    entry.handle = null;
    return handle === null ? Promise.resolve() : handle.stop().catch(() => undefined);
  };

  const syncVideo = (entry: Entry) => {
    if (entry.ask === null || entry.state.phase === "idle") return;
    const handle = entry.handle;
    if (handle === null) return;
    const shown = entry.holds > 0 && windowVisible;
    if (shown) {
      clearHidden(entry);
      if (!entry.state.video) {
        update(entry, { video: true });
        void handle.setWant(entry.ask).catch(() => undefined);
      }
      return;
    }
    if (!entry.state.video || entry.hiddenTimer !== null) return;
    entry.hiddenTimer = dependencies.setTimeout(() => {
      entry.hiddenTimer = null;
      if (entry.holds > 0 && windowVisible) return;
      if (entry.state.phase === "idle") return;
      update(entry, { video: false });
      void entry.handle?.setWant({ ...(entry.ask ?? DEFAULT_WATCH_WANT), encoding: null })
        .catch(() => undefined);
    }, HIDDEN_PAUSE_MS);
  };

  const syncAllVideo = () => {
    for (const entry of entries.values()) syncVideo(entry);
  };

  /** The page's visibility can change while the system froze its events; read it again. */
  const refreshWindowVisibility = () => {
    const visible = dependencies.windowVisible();
    if (visible === windowVisible) return;
    windowVisible = visible;
    syncAllVideo();
  };

  const watchWindow = () => {
    if (unwatchWindow !== null) return;
    unwatchWindow = dependencies.onWindowVisibility(() => {
      windowVisible = dependencies.windowVisible();
      syncAllVideo();
    });
    unwatchCall = dependencies.onCallChange(() => {
      const call = dependencies.callKey();
      for (const entry of entries.values()) {
        if (entry.call === call || entry.call === null) continue;
        entry.attempt += 1;
        void closeSession(entry);
        releaseCanvas(entry);
        clearEnded(entry);
        clearRetry(entry);
        entry.fullDelay = null;
        clearRestart(entry);
        entry.ask = null;
        entry.wanted = false;
        update(entry, idle(entry.state.key, entry.state.peer, entry.state.track));
      }
    });
    windowVisible = dependencies.windowVisible();
  };

  const unwatchWindowNow = () => {
    unwatchWindow?.();
    unwatchWindow = null;
    unwatchCall?.();
    unwatchCall = null;
  };

  /** Shows a notice; one that was about to go starts its least time again. */
  const raiseNotice = (entry: Entry, change: Pick<Partial<MediaEntryState>, "notice" | "catchingUp">) => {
    entry.noticeTimer = clearTimer(entry.noticeTimer);
    entry.noticeAt = dependencies.now();
    update(entry, change);
  };

  /**
   * The cause of the notice is over. It goes once it was shown for its least time, by itself: on a
   * screen that stands still no further frame comes to take it away.
   */
  const settleNotice = (entry: Entry) => {
    if (entry.state.notice === null && !entry.state.catchingUp) return;
    entry.noticeTimer = clearTimer(entry.noticeTimer);
    const left = entry.noticeAt + NOTICE_MIN_MS - dependencies.now();
    entry.noticeTimer = dependencies.setTimeout(() => {
      entry.noticeTimer = null;
      update(entry, { notice: null, catchingUp: false });
    }, Math.max(0, left));
  };

  const frameClearsNotice = (entry: Entry, frame: ViewerFrame): boolean => {
    if (entry.state.notice === null && !entry.state.catchingUp) return false;
    const shown = dependencies.now() - entry.noticeAt;
    return (frame.keyframe && shown >= NOTICE_MIN_MS) || shown >= NOTICE_MAX_MS;
  };

  const addFrameStats = (entry: Entry, frame: ViewerFrame) => {
    const stats = entry.stats;
    stats.received += 1;
    if (frame.captureUnixUs > 0) {
      const delay = Date.now() * 1_000 - frame.captureUnixUs;
      if (delay >= 0 && delay <= MAX_DELAY_US) {
        stats.delayUs += delay;
        stats.delays += 1;
      }
    }
    if (frame.keyframe && entry.keyframeAskedAt !== null) {
      stats.keyframesAnswered += 1;
      stats.keyframeWaitMs = Math.max(stats.keyframeWaitMs,
        dependencies.now() - entry.keyframeAskedAt);
      entry.keyframeAskedAt = null;
    }
  };

  /** A keyframe was asked for: counted, and timed from the first request none answered. */
  const countKeyframeAsked = (entry: Entry) => {
    entry.stats.keyframesAsked += 1;
    entry.keyframeAskedAt ??= dependencies.now();
  };

  const askKeyframe = (entry: Entry) => {
    if (entry.handle === null) return;
    countKeyframeAsked(entry);
    void entry.handle.requestKeyframe().catch(() => undefined);
  };

  /** The picture moved on to the frame of `timestampUs`: a freeze that was on is over. */
  const pictureDrew = (entry: Entry, timestampUs: number | null) => {
    const stoodStillMs = entry.freeze.drew(timestampUs, dependencies.now());
    if (stoodStillMs === null) return;
    trouble(entry, "watch-moving", `${Math.round(stoodStillMs)}ms`);
    settleNotice(entry);
  };

  function finishStats(entry: Entry, path: ViewerStats["path"], rttMs: number | null) {
    const window = entry.stats;
    const now = dependencies.now();
    const seconds = Math.max(0.001, (now - window.startedAt) / 1_000);
    const viewer: ViewerStats = {
      receivedFps: window.received / seconds,
      decodedFps: window.decoded / seconds,
      delayMs: window.delays === 0 ? null : Math.round(window.delayUs / window.delays / 1_000),
      ...entry.freeze.take(now),
      path,
      rttMs,
    };
    entry.stats = newStats(now);
    return { viewer, window };
  }

  function sendStats(entry: Entry, { viewer, window }: { viewer: ViewerStats; window: StatsWindow }) {
    const encoding = entry.ask?.encoding ?? null;
    const asked = entry.state.info?.encodings.find(each => each.id === encoding) ??
      entry.state.info?.encodings[0];
    const stats: MediaStats = {
      track: entry.state.track,
      encoding,
      captureFps: 0,
      encodeFps: 0,
      encodeMs: 0,
      bitrateBps: 0,
      keyframes: 0,
      droppedFrames: 0,
      deliveredWidth: entry.state.size?.width ?? null,
      deliveredHeight: entry.state.size?.height ?? null,
      askedWidth: asked?.width ?? 0,
      askedHeight: asked?.height ?? 0,
      droppedEncoderQueue: 0,
      droppedPipeline: 0,
      droppedHost: 0,
      bitsPerPixel: 0,
      receivedFps: viewer.receivedFps,
      decodedFps: viewer.decodedFps,
      delayMs: viewer.delayMs ?? 0,
      frozenMs: viewer.frozenMs,
      frozenCount: viewer.frozenCount,
      path: viewer.path,
      keyframesAsked: window.keyframesAsked,
      keyframesAnswered: window.keyframesAnswered,
      keyframeWaitMs: window.keyframeWaitMs,
      decoderErrors: window.decoderErrors,
      droppedDecode: window.droppedDecode,
      droppedBatches: window.droppedBatches,
      rewatches: window.rewatches,
    };
    void reportStatsLine(stats).catch(() => undefined);
  }

  const reportStats = async (entry: Entry, attempt: number) => {
    const handle = entry.handle;
    if (handle === null || entry.statsBusy) return;
    entry.statsBusy = true;
    let path: ViewerStats["path"] = null;
    let rttMs: number | null = null;
    try {
      const status = await handle.status().catch(() => null);
      if (status !== null) {
        path = status.path;
        rttMs = status.parentRttMs;
      }
    } finally {
      entry.statsBusy = false;
    }
    if (attempt !== entry.attempt || entry.handle !== handle) return;
    const finished = finishStats(entry, path, rttMs);
    update(entry, { stats: finished.viewer });
    sendStats(entry, finished);
  };

  const startStats = (entry: Entry, attempt: number) => {
    stopStats(entry);
    entry.stats = newStats(dependencies.now());
    entry.statsTimer = dependencies.setTimeout(function tick() {
      entry.statsTimer = null;
      if (attempt !== entry.attempt || entry.state.phase === "idle") return;
      void reportStats(entry, attempt);
      entry.statsTimer = dependencies.setTimeout(tick, STATS_INTERVAL_MS);
    }, STATS_INTERVAL_MS);
  };

  /** Makes a watch whose picture stands still again, as showing the window again would. */
  const rewatchFrozen = (entry: Entry) => {
    entry.rewatches.push(dependencies.now());
    entry.stats.rewatches += 1;
    trouble(entry, "watch-rewatch", String(entry.rewatches.length));
    entry.attempt += 1;
    void rewatch(entry, 0, closeSession(entry));
  };

  /** One look at a watch: does what the watchdog's step says when its picture stands still. */
  const checkFreeze = async (entry: Entry, attempt: number) => {
    const handle = entry.handle;
    if (handle === null) return;
    const { freeze } = entry;
    if (entry.holds === 0 || !windowVisible || !entry.state.video) {
      freeze.rest(dependencies.now());
      return;
    }
    const looked = freeze.look(dependencies.now());
    if (looked === "fine") return;
    let status: SubscriptionStatus | null = null;
    let gone = false;
    try {
      status = await handle.status();
    } catch (error) {
      gone = dependencies.errorCode(error) === NOT_WATCHING;
    }
    if (attempt !== entry.attempt || entry.handle !== handle) return;
    const now = dependencies.now();
    // It moved while the host answered.
    if (freeze.look(now) === "fine") return;
    if (looked === "silent" && !gone && status?.behind !== true) {
      freeze.rest(now);
      return;
    }
    const began = !freeze.frozen();
    entry.rewatches = entry.rewatches.filter(at => now - at < REWATCH_WINDOW_MS);
    const step = freeze.step(now, {
      placed: status !== null && status.depth !== null,
      gone,
      mayRewatch: entry.rewatches.length < MAX_FREEZE_REWATCHES,
    });
    if (began) trouble(entry, "watch-frozen", gone ? "gone" : looked);
    if (step === "wait") return;
    if (step === "rewatch") {
      rewatchFrozen(entry);
      return;
    }
    raiseNotice(entry, { catchingUp: true });
    askKeyframe(entry);
  };

  const watchFreezes = (entry: Entry, attempt: number) => {
    entry.freeze = createFreezeWatchdog(dependencies.now());
    const tick = async () => {
      entry.freezeTimer = null;
      if (attempt !== entry.attempt || entry.state.phase === "idle") return;
      refreshWindowVisibility();
      await checkFreeze(entry, attempt);
      if (attempt !== entry.attempt || entry.handle === null) return;
      entry.freezeTimer = dependencies.setTimeout(() => void tick(), FREEZE_TICK_MS);
    };
    entry.freezeTimer = dependencies.setTimeout(() => void tick(), FREEZE_TICK_MS);
  };

  const hooksOf = (entry: Entry, attempt: number): StreamDecoderHooks => ({
    onKeyframeNeeded: () => {
      if (attempt === entry.attempt) askKeyframe(entry);
    },
    onQueue: (frames, drawn, drawnTimestampUs) => {
      if (attempt !== entry.attempt) return;
      const delta = Math.max(0, drawn - entry.drawn);
      entry.drawn = drawn;
      entry.stats.decoded += delta;
      if (delta > 0) pictureDrew(entry, drawnTimestampUs);
      void entry.handle?.reportDecoder(frames, drawn);
    },
    onTrouble: ({ errors, dropped }) => {
      if (attempt !== entry.attempt) return;
      entry.stats.decoderErrors += errors;
      entry.stats.droppedDecode += dropped;
    },
    onSize: (size) => {
      if (attempt !== entry.attempt) return;
      clearFirstPicture(entry);
      entry.healthy = true;
      if (entry.fullDelay !== null) entry.fullDelay = null;
      // A fallback canvas takes the old picture's place at its first drawn frame.
      if (entry.pendingCanvas !== null) {
        entry.canvas = entry.pendingCanvas;
        entry.pendingCanvas = null;
      }
      update(entry, { playing: true, size, canvasVersion: entry.state.canvasVersion + 1,
        ...(entry.auto ? { notice: null, catchingUp: false } : {}) });
    },
    onFailed: (failure: DecodeFailure) => {
      if (attempt !== entry.attempt) return;
      void reportMediaError({ source: "decoder", name: failure }).catch(() => undefined);
      endEntry(entry, failure === "unsupported" ? "unsupported_codec" : "decode_failed");
    },
    onOverload: () => {
      if (attempt === entry.attempt) update(entry, { overloaded: true });
    },
    onCanvasReplaced: (canvas) => {
      if (attempt !== entry.attempt) return;
      entry.canvas = canvas;
      update(entry, { canvasVersion: entry.state.canvasVersion + 1 });
    },
  });

  const decoderOptionsOf = (entry: Entry, encoding: number) => ({
    encoding: encoding as 0 | 1,
    software: entry.state.track === "camera" && encoding === 1,
    freshCanvas: () => {
      const fresh = dependencies.createCanvas();
      entry.canvas = fresh;
      return fresh;
    },
  });

  /**
   * Opens a decoder for `encoding`: every `low` camera picture shares one worker, a `main` camera
   * and a screen each get their own.
   */
  const openDecoder = (entry: Entry, encoding: number, canvas: HTMLCanvasElement | OffscreenCanvas,
    attempt: number) => {
    const software = entry.state.track === "camera" && encoding === 1;
    const host = software
      ? (lowHost ??= dependencies.createDecoderHost("hub-screen-decode-low"))
      : dependencies.createDecoderHost(`hub-screen-decode-${entry.state.track}`);
    if (software) lowDecoders += 1;
    const options = decoderOptionsOf(entry, encoding);
    const decoder = host.create(hooksOf(entry, attempt), { ...options, canvas });
    entry.host = host;
    entry.decoder = decoder;
    entry.drawn = 0;
    // Another encoding numbers its own time, and its first picture is still to come.
    entry.freeze.rest(dependencies.now());
    entry.decoderEncoding = encoding;
    if (entry.state.info !== null) decoder.configure(entry.state.info);
  };

  /** Moves one picture to the encoding the publisher serves now, handing the canvas across. */
  const switchDecoder = async (entry: Entry, encoding: number) => {
    const attempt = entry.attempt;
    const old = entry.decoder;
    let offscreen: OffscreenCanvas | null = null;
    if (old !== null) {
      try { offscreen = await old.detach(); } catch { offscreen = null; }
    }
    if (attempt !== entry.attempt) return;
    closeDecoder(entry);
    // A platform that refuses the hand-back gets a fresh kept canvas, swapped in at its first
    // drawn frame so the old picture stays until the new encoding has one.
    if (offscreen === null) {
      entry.pendingCanvas = dependencies.createCanvas();
      openDecoder(entry, encoding, entry.pendingCanvas, attempt);
      return;
    }
    openDecoder(entry, encoding, offscreen, attempt);
  };

  const handlersOf = (entry: Entry, attempt: number): WatchHandlers => ({
    onInfo: (info) => {
      if (attempt !== entry.attempt) return;
      entry.generation = info.generation;
      clearRestart(entry);
      try {
        entry.decoder?.configure(info);
      } catch (error) {
        reportPageMediaError("decoder", error);
        endEntry(entry, "decode_failed");
        return;
      }
      update(entry, { phase: "watching", info, ended: null });
    },
    onFrame: (frame) => {
      if (attempt !== entry.attempt) return;
      if (entry.generation !== null && frame.generation.toString() !== entry.generation) return;
      if (frameClearsNotice(entry, frame)) {
        entry.noticeTimer = clearTimer(entry.noticeTimer);
        update(entry, { notice: null, catchingUp: false });
      } else if (frame.keyframe) {
        settleNotice(entry);
      }
      addFrameStats(entry, frame);
      entry.freeze.received(frame, dependencies.now());
      entry.decoder?.decode(frame);
    },
    onUnreadable: () => {
      if (attempt !== entry.attempt) return;
      entry.stats.droppedBatches += 1;
      countKeyframeAsked(entry);
    },
    onNotice: (notice) => {
      if (attempt !== entry.attempt) return;
      raiseNotice(entry, notice === "catching_up" ? { catchingUp: true } : { notice });
    },
    onServing: (serving) => {
      if (attempt !== entry.attempt) return;
      if (serving.encoding === null) {
        update(entry, { video: false });
        return;
      }
      if (entry.decoder !== null && serving.encoding !== entry.decoderEncoding) {
        void switchDecoder(entry, serving.encoding);
      }
    },
    onDraw: (status, color) => {
      if (attempt !== entry.attempt) return;
      draws.answered(entry.state.key, status, color);
    },
    onStroke: (stroke) => {
      if (attempt !== entry.attempt) return;
      draws.remoteStroke(entry.state.key, stroke);
    },
    onControl: (status, controller, allowShortcuts) => {
      if (attempt !== entry.attempt) return;
      const key = entry.state.key;
      if (status === "granted") {
        controls.answered(key, { status, allowShortcuts });
      } else if (status === "activity") {
        controls.answered(key, { status, controller });
      } else if (status === "available" || status === "unavailable" || status === "declined"
        || status === "revoked" || status === "expired") {
        controls.answered(key, { status });
      }
    },
    onEnded: (reason) => {
      if (attempt !== entry.attempt) return;
      endEntry(entry, reason);
    },
  });

  function finish(entry: Entry, reason: MediaEndedReason, quiet = false) {
    const peer = entry.state.peer;
    if (peer === null) {
      update(entry, idle(entry.state.key, null, entry.state.track));
      return;
    }
    clearEnded(entry);
    endedSeq += 1;
    if (reason === "stream_ended" || reason === "not_live") {
      const seq = endedSeq;
      entry.stageTimer = dependencies.setTimeout(() => {
        entry.stageTimer = null;
        const ended = entry.state.ended;
        if (entry.state.phase === "idle" && ended?.seq === seq) {
          update(entry, { ended: { ...ended, showStage: false } });
        }
      }, ENDED_STAGE_LINGER_MS);
      entry.endedTimer = dependencies.setTimeout(() => {
        entry.endedTimer = null;
        if (entry.state.ended?.seq === seq) update(entry, { ended: null });
      }, ENDED_LINGER_MS);
    }
    update(entry, {
      ...idle(entry.state.key, peer, entry.state.track),
      ended: {
        peer,
        track: entry.state.track,
        reason,
        seq: endedSeq,
        ...(quiet ? { quiet } : {}),
      },
    });
  }

  function endEntry(entry: Entry, reason: WatchEndReason | "decode_failed") {
    const wasAuto = entry.auto;
    const healthy = entry.healthy;
    entry.attempt += 1;
    void closeSession(entry);
    if (reason === "stopped" || reason === "call_left") {
      update(entry, idle(entry.state.key, entry.state.peer, entry.state.track));
      return;
    }
    if (reason === "link_lost" && (!wasAuto || healthy)) {
      void rewatch(entry);
      return;
    }
    if (reason === "full" && entry.wanted && entry.ask !== null) {
      entry.fullDelay = fullRetryDelay(entry.fullDelay);
      clearRetry(entry);
      if (entry.fullDelay !== null) {
        entry.retryTimer = dependencies.setTimeout(() => {
          entry.retryTimer = null;
          if (!entry.wanted || entry.ask === null) return;
          update(entry, { ended: null });
          void run(entry, false);
        }, entry.fullDelay);
      }
    }
    if (reason === "stream_ended" || reason === "not_live") {
      entry.restart = {
        until: Date.now() + RESTART_WAIT_MS,
        at: null,
        timer: null,
      };
    }
    finish(entry, reason);
  }

  const wait = (entry: Entry, ms: number) => new Promise<void>((resolve) => {
    clearRetry(entry);
    entry.finishWait = resolve;
    entry.retryTimer = dependencies.setTimeout(() => {
      entry.retryTimer = null;
      entry.finishWait = null;
      resolve();
    }, ms);
  });

  const openOnce = async (entry: Entry, attempt: number): Promise<Opened> => {
    const peer = entry.state.peer!;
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
    if (attempt !== entry.attempt || entry.ask === null) return "cancelled";
    const call = dependencies.callKey();
    entry.call = call;
    entry.sessions += 1;
    update(entry, {
      phase: "starting",
      session: entry.sessions,
      info: null,
      playing: false,
      size: null,
      notice: entry.auto ? "reconnecting" : null,
      catchingUp: false,
      video: true,
      ended: null,
      stats: null,
    });
    entry.noticeAt = dependencies.now();
    let handle: WatchHandle;
    try {
      handle = await dependencies.subscribe(
        peer,
        entry.state.track,
        entry.ask,
        decoders,
        h264Level,
        handlersOf(entry, attempt),
      );
    } catch (error) {
      if (attempt !== entry.attempt) return "cancelled";
      return { ok: false, code: dependencies.errorCode(error) };
    }
    if (attempt !== entry.attempt || entry.ask === null ||
      dependencies.callKey() !== entry.call) {
      await handle.stop().catch(() => undefined);
      return "cancelled";
    }
    entry.handle = handle;
    try {
      openDecoder(entry, entry.ask.encoding, canvasFor(entry), attempt);
      watchWindow();
      update(entry, { phase: "watching" });
      startStats(entry, attempt);
      entry.keyframeAskedAt = null;
      watchFreezes(entry, attempt);
      syncVideo(entry);
      clearFirstPicture(entry);
      const firstPicture = () => {
        entry.firstPictureTimer = null;
        if (attempt !== entry.attempt || entry.state.phase === "idle" || entry.state.playing) return;
        // Nobody looks, so no picture was asked for: the wait starts over.
        if (!windowVisible || entry.holds === 0 || !entry.state.video) {
          entry.firstPictureTimer = dependencies.setTimeout(firstPicture, FIRST_PICTURE_TIMEOUT_MS);
          return;
        }
        trouble(entry, "watch-no-picture", "timeout");
        endEntry(entry, "link_lost");
      };
      entry.firstPictureTimer = dependencies.setTimeout(firstPicture, FIRST_PICTURE_TIMEOUT_MS);
      return { ok: true };
    } catch (error) {
      reportPageMediaError("decoder", error);
      void closeSession(entry);
      return { ok: false, code: "screen_share_decode_failed" };
    }
  };

  const run = async (entry: Entry, auto: boolean): Promise<MediaWantResult> => {
    const attempt = entry.attempt;
    const startedAt = dependencies.now();
    entry.auto = auto;
    entry.healthy = false;
    for (;;) {
      if (attempt !== entry.attempt || entry.ask === null) return { ok: false, reason: "cancelled" };
      const opened = await openOnce(entry, attempt);
      if (opened === "cancelled" || attempt !== entry.attempt) return { ok: false, reason: "cancelled" };
      if (opened.ok) return { ok: true };
      if (opened.code === UNREACHABLE && dependencies.now() - startedAt < UNREACHABLE_GIVE_UP_MS) {
        await wait(entry, UNREACHABLE_RETRY_MS);
        continue;
      }
      if (opened.code === STILL_WATCHING &&
        dependencies.now() - startedAt < STILL_WATCHING_GIVE_UP_MS) {
        await wait(entry, STILL_WATCHING_RETRY_MS);
        continue;
      }
      if (auto) finish(entry, "link_lost");
      else finish(entry, "unavailable", true);
      return { ok: false, reason: "backend", code: opened.code };
    }
  };

  /**
   * The link to the sharer was lost, or the picture stood still: watch again once, if still live.
   * A lost link waits a random moment first, so a sharer's viewers do not all come back at once. A
   * watch this page ended itself is `released` first: the host refuses a second one beside it.
   */
  const rewatch = async (entry: Entry, jitterMs = REWATCH_JITTER_MS, released?: Promise<void>) => {
    const attempt = entry.attempt;
    clearRetry(entry);
    const call = dependencies.callKey();
    update(entry, {
      ...idle(entry.state.key, entry.state.peer, entry.state.track),
      phase: "starting",
      notice: "reconnecting",
    });
    if (released !== undefined) {
      await Promise.race([released, wait(entry, RELEASE_WAIT_MS)]);
      if (attempt !== entry.attempt) return;
      clearRetry(entry);
    }
    const waitMs = Math.floor(dependencies.random() * jitterMs);
    if (waitMs > 0) {
      await wait(entry, waitMs);
      if (attempt !== entry.attempt) return;
    }
    if (dependencies.callKey() !== call) { finish(entry, "link_lost"); return; }
    const live = await dependencies.isSharerLive(entry.state.peer!).catch(() => false);
    if (attempt !== entry.attempt) return;
    if (dependencies.callKey() !== call) { finish(entry, "link_lost"); return; }
    if (!live) { finish(entry, "link_lost"); return; }
    entry.auto = true;
    await run(entry, true);
  };

  const entryFor = (key: string): Entry => {
    const existing = entries.get(key);
    if (existing !== undefined) return existing;
    const parts = key.split(":");
    const track: MediaTrack = parts.pop() === "camera" ? "camera" : "screen";
    const deviceId = parts.pop() ?? "";
    const accountId = parts.join(":");
    const peer = accountId === "" ? null : { accountId, deviceId };
    const entry: Entry = {
      state: idle(key, peer, track),
      ask: null,
      wanted: false,
      handle: null,
      decoder: null,
      host: null,
      decoderEncoding: 0,
      canvas: null,
      canvasSession: 0,
      sessions: 0,
      pendingCanvas: null,
      holds: 0,
      attempt: 0,
      hiddenTimer: null,
      firstPictureTimer: null,
      endedTimer: null,
      stageTimer: null,
      retryTimer: null,
      finishWait: null,
      noticeAt: 0,
      noticeTimer: null,
      fullDelay: null,
      auto: false,
      healthy: false,
      call: null,
      announced: null,
      generation: null,
      restart: null,
      stats: newStats(dependencies.now()),
      statsTimer: null,
      statsBusy: false,
      drawn: 0,
      keyframeAskedAt: null,
      freeze: createFreezeWatchdog(dependencies.now()),
      freezeTimer: null,
      rewatches: [],
    };
    entries.set(key, entry);
    return entry;
  };

  const stopEntry = (entry: Entry) => {
    entry.attempt += 1;
    entry.fullDelay = null;
    entry.wanted = false;
    entry.announced = null;
    entry.generation = null;
    entry.ask = null;
    clearHidden(entry);
    clearRetry(entry);
    clearEnded(entry);
    clearRestart(entry);
    void closeSession(entry);
    releaseCanvas(entry);
    update(entry, idle(entry.state.key, entry.state.peer, entry.state.track));
  };

  return {
    getState(key) {
      const entry = entries.get(key);
      if (entry !== undefined) return entry.state;
      let idle = idles.get(key);
      if (idle === undefined) {
        idle = { ...NO_STATE, key };
        idles.set(key, idle);
      }
      return idle;
    },
    states() {
      return [...entries.values()].map(entry => entry.state);
    },
    version: () => version,
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    async want(key, ask, options) {
      refreshWindowVisibility();
      const entry = entryFor(key);
      if (ask === null) {
        stopEntry(entry);
        return { ok: true };
      }
      const generation = options?.generation;
      if (generation != null && generation !== entry.announced) {
        if (entry.announced !== null && entry.wanted) stopEntry(entry);
        entry.announced = generation;
        entry.generation = generation;
      }
      const ended = entry.state.ended;
      // A size change is not a request to retry a failed generation.
      if (generation != null && ended && ended.reason !== "stream_ended" &&
        ended.reason !== "not_live" && !options?.retry) {
        entry.ask = { ...ask };
        return { ok: true };
      }
      const same = entry.wanted && entry.ask !== null &&
        entry.ask.encoding === ask.encoding &&
        entry.ask.maxTemporal === ask.maxTemporal &&
        entry.ask.maxHeight === ask.maxHeight;
      const encodingChanged = entry.ask !== null && entry.ask.encoding !== ask.encoding;
      if (!same) entry.ask = { ...ask };
      entry.wanted = true;
      if (entry.state.phase !== "idle") {
        if (!same) {
          entry.state = { ...entry.state, ended: null };
          await entry.handle?.setWant(ask).catch(() => undefined);
          // The viewer picked another encoding: move the picture to that decoder's class.
          if (encodingChanged && entry.decoder !== null) await switchDecoder(entry, ask.encoding);
          syncVideo(entry);
        }
        return { ok: true };
      }
      clearEnded(entry);
      clearRetry(entry);
      if (options?.retry) update(entry, { ended: null });
      entry.fullDelay = null;
      // A screen that ended and comes back within the minute is watched again, spread out.
      if (entry.restart !== null) {
        if (Date.now() > entry.restart.until) {
          clearRestart(entry);
        } else {
          const at = entry.restart.at ?? dependencies.now() +
            Math.floor(dependencies.random() * REWATCH_JITTER_MS);
          entry.restart.at = at;
          const delay = Math.max(0, at - dependencies.now());
          const attempt = ++entry.attempt;
          entry.retryTimer = dependencies.setTimeout(() => {
            entry.retryTimer = null;
            if (attempt !== entry.attempt || !entry.wanted) return;
            clearRestart(entry);
            void run(entry, false);
          }, delay);
          return { ok: true };
        }
      }
      clearRestart(entry);
      return run(entry, false);
    },
    canvasOf(key) {
      return entries.get(key)?.canvas ?? null;
    },
    holdStage(key) {
      refreshWindowVisibility();
      const entry = entryFor(key);
      entry.holds += 1;
      syncVideo(entry);
      let released = false;
      return () => {
        if (released) return;
        released = true;
        entry.holds = Math.max(0, entry.holds - 1);
        syncVideo(entry);
      };
    },
    stageShown(key) {
      return (entries.get(key)?.holds ?? 0) > 0;
    },
    async requestDraw(key) {
      const handle = entries.get(key)?.handle ?? null;
      if (handle === null) return;
      await handle.requestDraw();
      draws.asked(key);
    },
    sendStroke(key, batch) {
      entries.get(key)?.handle?.sendStroke(batch);
    },
    async requestControl(key) {
      const handle = entries.get(key)?.handle ?? null;
      if (handle === null) return;
      await handle.requestControl();
    },
    sendControlInput(key, events) {
      entries.get(key)?.handle?.sendControlInput(events);
    },
    async releaseControl(key) {
      const handle = entries.get(key)?.handle ?? null;
      if (handle === null) return;
      await handle.releaseControl();
    },
    stopAll() {
      for (const entry of [...entries.values()]) stopEntry(entry);
      unwatchWindowNow();
      notify();
      return Promise.resolve();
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

/** Whether two peers are the same device. */
export function samePeer(left: StreamPeer, right: StreamPeer): boolean {
  return left.accountId === right.accountId && left.deviceId === right.deviceId;
}

/** The call this device is in: a Space's voice channel or a DM call, `null` in none. */
function currentCallKey(): string | null {
  const owner = activeCallOwner(scopedVoiceStore.getState(), dmCallStore.getState());
  return owner?.kind === "scoped" ? `voice:${owner.channel.joinId}`
    : owner ? `dm:${owner.call.callId}` : null;
}

/** The registry's view of the real webview and bridge. */
function browserDependencies(): MediaRegistryDependencies {
  return {
    decoders: async () => (await screenShareCapabilities.load()).decoders,
    h264Level: async () => (await screenShareCapabilities.load()).h264Level,
    subscribe: (peer, track, ask, decoders, h264Level, handlers) =>
      subscribeStream(peer, track, ask, decoders, h264Level, handlers),
    createDecoderHost: (name) => createDecodeHost(
      name === undefined ? undefined : () => {
        const worker = new Worker(new URL("./decode.worker.ts", import.meta.url), {
          type: "module",
          name,
        });
        return worker;
      },
    ),
    createCanvas: () => {
      const canvas = document.createElement("canvas");
      canvas.setAttribute("data-scope", "stream-stage");
      canvas.setAttribute("data-part", "canvas");
      return canvas;
    },
    isSharerLive: isPeerLive,
    onCallChange(listener) {
      let before = currentCallKey();
      const changed = () => {
        const next = currentCallKey();
        if (next !== before) { before = next; listener(); }
      };
      const stopVoice = scopedVoiceStore.subscribe(changed);
      const stopDm = dmCallStore.subscribe(changed);
      return () => { stopVoice(); stopDm(); };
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

/** The app's one subscription registry. */
export const mediaRegistry: MediaRegistry = createMediaRegistry(browserDependencies());
