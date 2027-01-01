// The call's media runtime (M6; design 4.7, 4.11): one owner for every call kind. It holds the
// tiles the stage shows and the pictures this device chose, runs the pure selection policy
// (`selectSubscriptions` in `callMediaModel.ts`) against the subscription registry
// (`screenShare/mediaRegistry`), and keeps the camera's own consent lifetime.
//
//   const lease = callMediaRuntime.enter(session);
//   callMediaRuntime.holdStage(session.requestKey, "classic");   // this host shows the call
//   callMediaRuntime.setTiles(measuredTiles);
//   callMediaRuntime.setPinned(mediaKeyOf(peer));
//   await callMediaRuntime.watchScreen(peer);                    // Watch: the one screen
//   await callMediaRuntime.stopScreen();
//
// Only visible tiles ask; the first announced screen opens on its own in every call kind (owner
// rule: no Watch click to see a stream), and a second shows a Switch card. One screen is watched
// per device. A tile hidden for ten seconds stops; a hidden window, a background app or the app
// lock stops every subscription.
// One host shows a call: the Canvas panel outranks the classic view, and the other host says
// "Shown in the call panel".

import { createCallCameraCapture } from "./callCameraCapture";
import type { StreamPeer } from "../../bridge/screenShareBridge";
import { cameraOn, startCamera, stopCamera } from "../screenShare/publishers";
import { mediaRegistry, mediaKey, type MediaRegistry } from "../screenShare/watchController";
import { callMessages } from "../../i18n/callMessages";
import { toast } from "../../shared/ui/overlay/toast";
import { watchEndedNotice, watchFailureText,
  type ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  cameraIntentStep, healthStep, initialHealth, mediaPeerKey,
  screenKey, selectSubscriptions, type CallMediaSession, type CallMediaSnapshot,
  type HealthState, type SelectionResult, type VisibleTile, type WatchedScreen,
} from "./callMediaModel";

/** A tile hidden for this long is unsubscribed (design 4.7). */
export const HIDDEN_GRACE_MS = 10_000;
/** How often the runtime samples each subscription's health. */
export const HEALTH_TICK_MS = 1_000;

type StageHost = "classic" | "canvas";

interface Dependencies {
  registry: MediaRegistry;
  start(current: () => boolean, call: { oneToOne: boolean }): Promise<boolean>;
  stop(): Promise<void>;
  /** This device's camera is being shared now, whoever ended it last. */
  cameraShared(): boolean;
  text(): MessageCatalog["screenShare"];
  notify(notice: ScreenShareNotice): void;
  device(): "desktop" | "phone";
  /** Where the page's camera ask decisions go; console.info in production. */
  log?(message: string): void;
}

interface StageHold { requestKey: string; host: StageHost }

export function createCallMediaRuntime(deps: Dependencies = {
  registry: mediaRegistry,
  start: (current, call) => startCamera(current, call),
  stop: stopCamera,
  cameraShared: () => cameraOn(),
  text: () => callMessages().screenShare,
  notify: ({ tone, title, key }) => void toast.show({ tone, title, dedupeKey: key }),
  device: () => isMobileRuntime() ? "phone" : "desktop",
}) {
  let session: CallMediaSession | null = null;
  let lease: object | null = null;
  let intent: { callId: string; consumed: boolean } | null = null;
  let visible = false;
  let backgroundStopped = false;
  const stageHolds = new Map<object, StageHold>();
  let tiles: VisibleTile[] = [];
  let pinnedKey: string | null = null;
  let watched: WatchedScreen | null = null;
  const ignored = new Set<string>();
  const health = new Map<string, HealthState>();
  /** What this runtime has asked the registry for, and when a hidden one stops. */
  const wanted = new Map<string, { askKey: string }>();
  const announced = new Set<string>();
  /** Media keys told "full" since they last played: the tile says why it waits while the watch
   * asks again on its own, so the toast comes once, not at every ask. */
  const toldFull = new Set<string>();
  const stops = new Map<string, ReturnType<typeof setTimeout>>();
  let page = 0;
  let pages = 1;
  let revision = 0;
  let work = Promise.resolve();
  let healthTimer: ReturnType<typeof setInterval> | null = null;
  let snapshot: CallMediaSnapshot = {
    primary: false, page: 0, pages: 1, cameras: [], pinned: null, watchedScreen: null,
    kind: "dm",
  };
  const listeners = new Set<() => void>();
  const notify = () => { for (const listener of [...listeners]) listener(); };
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const capture = createCallCameraCapture(deps, subscribe);
  const log = deps.log ?? ((message: string) => console.info(message));
  const announcedCameras = new Set<string>();
  const cameraAsks = new Map<string, string>();

  const askKey = (encoding: number, maxTemporal: number, maxHeight: number) =>
    `${encoding}:${maxTemporal}:${maxHeight}`;

  const authorized = (peer: StreamPeer) => session?.participants.some(
    candidate => mediaPeerKey(candidate) === mediaPeerKey(peer),
  ) === true;

  const primaryHost = (requestKey: string): StageHost | null => {
    let classic: StageHost | null = null;
    for (const hold of stageHolds.values()) {
      if (hold.requestKey !== requestKey) continue;
      if (hold.host === "canvas") return "canvas";
      classic = "classic";
    }
    return classic;
  };

  const hostState = (requestKey: string | null, host: StageHost): "none" | "primary" | "secondary" => {
    if (requestKey === null) return "none";
    const primary = primaryHost(requestKey);
    if (primary === null) return "none";
    return primary === host ? "primary" : "secondary";
  };

  const clearHealth = () => {
    if (healthTimer !== null) clearInterval(healthTimer);
    healthTimer = null;
    health.clear();
  };

  const sampleHealth = () => {
    if (session === null) return;
    const at = Date.now();
    let changed = false;
    for (const [key, previous] of health) {
      const state = deps.registry.getState(key);
      const troubled = state.phase === "watching" &&
        (state.notice === "catching_up" || state.overloaded === true);
      const next = healthStep(previous, troubled, at);
      if (next.lowered !== previous.lowered) changed = true;
      health.set(key, next);
    }
    if (changed) sync();
  };

  const startHealth = () => {
    clearHealth();
    healthTimer = setInterval(sampleHealth, HEALTH_TICK_MS);
  };

  /** The registry's state says a new watch ended; the person is told once, if it is news. */
  const announceEnded = (keys: readonly string[]) => {
    if (!visible || session === null || !session.current()) return;
    for (const key of keys) {
      const state = deps.registry.getState(key);
      if (state.playing) toldFull.delete(key);
      if (state.ended === null || state.ended.quiet) continue;
      const tag = `${key}:${state.ended.seq}`;
      if (announced.has(tag)) continue;
      announced.add(tag);
      if (state.ended.reason === "full") {
        if (toldFull.has(key)) continue;
        toldFull.add(key);
      }
      const notice = watchEndedNotice(deps.text(), state.ended.reason);
      deps.notify({ ...notice, key: `${notice.key}:${tag}` });
    }
  };

  const applyWants = (selection: SelectionResult, immediate: boolean, retry?: string) => {
    const selected = new Map(selection.wants.map(want => [want.key, want]));
    const generations = new Map(session?.streams.map(stream =>
      [mediaKey(stream.sharer, stream.track), stream.info.generation] as const));
    for (const [key, want] of selected) {
      const timer = stops.get(key);
      if (timer !== undefined) { clearTimeout(timer); stops.delete(key); }
      const asked = wanted.get(key);
      const generation = generations.get(key) ?? null;
      const askKeyNow = generation + ":" +
        askKey(want.ask.encoding, want.ask.maxTemporal, want.ask.maxHeight);
      if (asked?.askKey === askKeyNow && retry !== key) continue;
      wanted.set(key, { askKey: askKeyNow });
      void deps.registry.want(key, want.ask, { generation, retry: retry === key }).then((result) => {
        if (!result.ok && result.reason === "backend" && selection.screen !== null &&
          key === mediaKey(selection.screen.peer, "screen")) {
          const title = watchFailureText(deps.text(), result);
          if (title) deps.notify({ tone: "warning", title, key: "screen-watch-failed" });
        }
      }).catch(() => undefined);
    }
    for (const key of [...wanted.keys()]) {
      if (selected.has(key)) continue;
      if (immediate) {
        const timer = stops.get(key);
        if (timer !== undefined) { clearTimeout(timer); stops.delete(key); }
        wanted.delete(key);
        void deps.registry.want(key, null).catch(() => undefined);
        continue;
      }
      if (stops.has(key)) continue;
      stops.set(key, setTimeout(() => {
        stops.delete(key);
        if (wanted.get(key)?.askKey === undefined) return;
        wanted.delete(key);
        void deps.registry.want(key, null).catch(() => undefined);
      }, HIDDEN_GRACE_MS));
    }
  };

  const noteCameraAsks = (current: CallMediaSession | null,
    wants: ReadonlySet<string>) => {
    if (current === null) return;
    for (const stream of current.streams) {
      if (stream.track !== "camera") continue;
      const peer = mediaPeerKey(stream.sharer);
      const tag = `${peer}:${stream.info.generation}`;
      if (!announcedCameras.has(tag)) {
        announcedCameras.add(tag);
        log(`media: a peer's camera was announced peer=${peer} generation=${stream.info.generation}`);
      }
      let state: string;
      if (wants.has(peer)) state = "asked";
      else if (!visible) state = "window-hidden";
      else if (!current.ready || !current.current()) state = "call-not-ready";
      else if (!primaryHost(current.requestKey)) state = "stage-hidden";
      else if (hostState(current.requestKey, "classic") !== "primary") state = "stage-secondary";
      else if (!current.participants.some(person => mediaPeerKey(person) === peer)) {
        state = "not-participant";
      } else if (!tiles.some(tile => tile.track === "camera" &&
        mediaPeerKey(tile.peer) === peer)) state = "no-visible-tile";
      else state = "not-selected";
      if (cameraAsks.get(peer) === state) continue;
      cameraAsks.set(peer, state);
      if (state === "asked") log(`media: page asked for camera peer=${peer}`);
      else log(`media: page did not ask for camera peer=${peer} reason=${state}`);
    }
  };

  const sync = (retry?: string) => {
    const mine = ++revision;
    const current = session;
    const requestKey = current?.requestKey ?? null;
    const host = hostState(requestKey, "classic");
    const primary = requestKey !== null && primaryHost(requestKey) !== null;
    const shown = current !== null && visible && current.ready && current.current() && primary;
    const device = deps.device();
    if (!shown || current === null) {
      noteCameraAsks(current, new Set());
      applyWants({
        wants: [], page: 0, pages: 1, screen: watched, mainCount: 0,
      }, true);
      snapshot = {
        primary: false, page: 0, pages: 1, cameras: [], pinned: null, watchedScreen: null,
        kind: current?.kind ?? "dm",
      };
      notify();
      return;
    }
    const lowered = new Map<string, boolean>();
    for (const [key, state] of health) lowered.set(key, state.lowered);
    const selection = selectSubscriptions({
      self: current.self,
      participants: current.participants,
      streams: current.streams,
      tiles,
      pinned: pinnedKey,
      watchedScreen: watched,
      ignoredScreens: [...ignored],
      device,
      page,
      health: lowered,
    });
    page = selection.page;
    pages = selection.pages;
    watched = selection.screen;
    for (const want of selection.wants) {
      if (!health.has(want.key)) health.set(want.key, initialHealth());
    }
    noteCameraAsks(current, new Set(selection.wants
      .filter(want => want.track === "camera")
      .map(want => mediaPeerKey(want.peer))));
    applyWants(selection, false, retry);
    snapshot = {
      primary: host === "primary",
      page,
      pages,
      cameras: selection.wants.filter(want => want.track === "camera")
        .map(want => want.key),
      pinned: pinnedKey,
      watchedScreen: watched === null ? null : mediaKey(watched.peer, "screen"),
      kind: current.kind,
    };
    notify();
    const stopping = [...wanted.keys()];
    const mineNow = mine;
    work = work.then(async () => {
      if (mineNow !== revision) return;
      // A watch that already ended while this sync ran is told, once.
      announceEnded(stopping);
    }).catch(() => undefined);
  };

  function update(next: CallMediaSession) {
    const newlyGranted = next.granted &&
      (session?.requestKey !== next.requestKey || !session.granted);
    const kindChanged = session?.kind !== next.kind;
    session = next;
    if (kindChanged) { watched = null; ignored.clear(); pinnedKey = null; }
    const waiting = intent?.callId === next.requestKey && !intent.consumed;
    const decision = cameraIntentStep(intent, { callId: next.requestKey, ready: next.ready,
      requested: next.requested, granted: next.granted && next.mayShare },
      next.available, next.cancelled || (!visible && next.granted));
    intent = decision.intent;
    if (visible && waiting && next.ready && next.requested && next.granted &&
      next.available !== null && (!next.available || !next.mayShare)) {
      // No camera here, or no right to send one (as the native refusal says).
      deps.notify({ tone: "warning", key: "camera-start-failed",
        title: next.available ? deps.text().cameraNotAllowed : deps.text().cameraFailed });
    }
    if (!visible && newlyGranted) cancelCapture();
    if (decision.start && visible && next.current()) {
      beginCapture();
    }
    if (capture.active() &&
      (!visible || !next.ready || !next.mayShare || !next.current())) cancelCapture();
    sync();
  }

  function beginCapture() {
    const held = lease;
    capture.start(session!, () => held === lease && visible && session !== null &&
      session.ready && session.mayShare && session.current());
  }

  /**
   * The camera the background stopped comes back with the app, in the same call and once its stop
   * has finished; a call that may not send one any more says that it is off.
   */
  async function resumeCamera() {
    const held = lease;
    await capture.drained();
    if (held === null || held !== lease || !visible || !session?.current()) return;
    if (capture.active() || deps.cameraShared()) return;
    if (session.ready && !session.cancelled && session.mayShare && session.available) beginCapture();
    else deps.notify({ tone: "info", title: deps.text().cameraBackground, key: "camera-background" });
  }

  function cancelCapture(consume = true) {
    if (consume && intent !== null) intent = { ...intent, consumed: true };
    capture.stop();
  }

  const stopWatching = () => {
    if (watched === null) return;
    ignored.add(screenKey(watched.peer, watched.generation));
    const key = mediaKey(watched.peer, "screen");
    watched = null;
    wanted.delete(key);
    const timer = stops.get(key);
    if (timer !== undefined) { clearTimeout(timer); stops.delete(key); }
    void deps.registry.want(key, null).catch(() => undefined);
    sync();
  };

  return {
    subscribe,
    getSnapshot: () => snapshot,
    enter(next: CallMediaSession) {
      clearHealth();
      cancelCapture(session?.granted === true || capture.active());
      for (const timer of stops.values()) clearTimeout(timer);
      stops.clear();
      for (const key of wanted.keys()) void deps.registry.want(key, null).catch(() => undefined);
      wanted.clear();
      backgroundStopped = false;
      const token = {};
      lease = token;
      page = 0;
      pinnedKey = null;
      watched = null;
      ignored.clear();
      toldFull.clear();
      tiles = [];
      update(next);
      startHealth();
      return {
        update(next: CallMediaSession) { if (lease === token) update(next); },
        release() {
          if (lease !== token) return;
          clearHealth();
          cancelCapture(session?.granted === true || capture.active());
          for (const timer of stops.values()) clearTimeout(timer);
          stops.clear();
          for (const key of wanted.keys()) void deps.registry.want(key, null).catch(() => undefined);
          wanted.clear();
          backgroundStopped = false;
          session = null;
          lease = null;
          tiles = [];
          sync();
        },
      };
    },
    // App visibility owns capture consent; collapsing the stage only releases reception.
    setVisible(shown: boolean) {
      if (visible === shown) return;
      visible = shown;
      if (!shown && deps.cameraShared()) backgroundStopped = true;
      if (!shown && (session?.granted || capture.active())) cancelCapture();
      if (shown && backgroundStopped) {
        backgroundStopped = false;
        void resumeCamera();
      }
      sync();
    },
    holdStage(requestKey: string, host: StageHost = "classic") {
      const token = {};
      stageHolds.set(token, { requestKey, host });
      sync();
      return () => { stageHolds.delete(token); sync(); };
    },
    /** This host's standing: the Canvas panel outranks the classic view for one call. */
    hostState,
    setTiles(next: readonly VisibleTile[]) {
      const same = tiles.length === next.length && tiles.every((tile, index) =>
        tile.peer.accountId === next[index]?.peer.accountId &&
        tile.peer.deviceId === next[index]?.peer.deviceId &&
        tile.track === next[index]?.track &&
        Math.abs(tile.height - (next[index]?.height ?? 0)) < 0.5);
      if (same) return;
      tiles = [...next];
      sync();
    },
    setPinned(key: string | null) {
      if (pinnedKey === key) return;
      pinnedKey = key;
      sync();
    },
    /** Escape or a second press: the enlarged picture returns to the grid, still live. */
    clearFocus() {
      if (pinnedKey === null) return;
      pinnedKey = null;
      sync();
    },
    retryWatch(key: string) {
      if (!wanted.has(key) || deps.registry.getState(key).ended === null) return;
      sync(key);
    },
    setPage(next: number) {
      page = Math.max(0, Math.trunc(next));
      sync();
    },
    async watchScreen(peer: StreamPeer) {
      if (!authorized(peer) || session === null) return false;
      const stream = session.streams.find(candidate => candidate.track === "screen" &&
        mediaPeerKey(candidate.sharer) === mediaPeerKey(peer));
      if (stream === undefined) return false;
      watched = { peer: stream.sharer, generation: stream.info.generation };
      ignored.delete(screenKey(stream.sharer, stream.info.generation));
      pinnedKey = null;
      sync();
      let pending: Promise<void>;
      do { pending = work; await pending; } while (pending !== work);
      const state = deps.registry.getState(mediaKey(stream.sharer, "screen"));
      return state.phase === "watching";
    },
    stopScreen() {
      stopWatching();
    },
    requestCamera(requestKey: string) {
      if (capture.active() || session?.requestKey !== requestKey || !session.granted) return;
      intent = { callId: requestKey, consumed: false };
      update(session);
    },
    cameraOff() { backgroundStopped = false; cancelCapture(); return capture.drained(); },
    cameraOn() {
      cancelCapture();
      if (!visible || !session?.ready || session.cancelled || !session.mayShare ||
        !session.available || !session.current()) return;
      beginCapture();
    },
    /** The frame health signal a tile reports: skipped or late frames lower the picture first. */
    reportTrouble(key: string, troubled: boolean) {
      const previous = health.get(key) ?? initialHealth();
      const next = healthStep(previous, troubled, Date.now());
      health.set(key, next);
      if (next.lowered !== previous.lowered) sync();
    },
  };
}

export type CallMediaRuntime = ReturnType<typeof createCallMediaRuntime>;

export const callMediaRuntime = createCallMediaRuntime();
