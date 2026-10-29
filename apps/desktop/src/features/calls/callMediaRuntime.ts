import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import { startCamera, stopCamera } from "../screenShare/cameraActions";
import { createCameraWatchController, watchController,
  type WatchController, type WatchEndedReason } from "../screenShare/watchController";
import { callMessages } from "./callMessages";
import { toast } from "../../shared/ui/overlay/toast";
import { watchEndedNotice, watchFailureText,
  type ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";
import { cameraIntentStep, cameraPage, mediaPeerKey, type CameraIntent } from "./callMediaModel";

export interface CallMediaSession {
  key: string;
  /** One consent request survives lock/reconnect attachment changes. */
  requestKey: string;
  ready: boolean;
  cancelled: boolean;
  mayShare: boolean;
  granted: boolean;
  requested: boolean;
  available: boolean | null;
  streams: readonly AnnouncedStream[];
  cameraHints?: readonly StreamPeer[];
  prepareReception?(peers: readonly StreamPeer[]): Promise<void>;
  participants: readonly StreamPeer[];
  cap: 1 | 2 | 4;
  synchronizeCamera?(on: boolean): Promise<void>;
  current(): boolean;
}
export interface CameraWatch {
  peer: StreamPeer; generation: string | null; controller: WatchController;
  reason: WatchEndedReason | null;
}
interface OwnedWatch extends CameraWatch { active: boolean; unsubscribe(): void }
export interface CallMediaSnapshot {
  mode: "cameras" | "screen";
  page: number;
  pages: number;
  cameras: readonly CameraWatch[];
}
interface Dependencies {
  camera(): WatchController;
  screen: WatchController;
  start(current: () => boolean): Promise<boolean>;
  stop(): Promise<void>;
  text(): MessageCatalog["screenShare"];
  notify(notice: ScreenShareNotice): void;
}

/** Cancel permission observers immediately; a late capture must pass the same lifetime guard. */
export function startCallCameraCapture(
  subscribe: (changed: () => void) => () => void, current: () => boolean,
  start: Dependencies["start"], stop: Dependencies["stop"],
): () => void {
  let active = true;
  const valid = () => active && current();
  const release = (cancel = false) => {
    if (!active) return;
    active = false;
    unsubscribe();
    if (cancel) void stop();
  };
  const unsubscribe = subscribe(() => { if (!valid()) release(true); });
  void start(valid).finally(() => release()).catch(() => undefined);
  return () => release(true);
}

export function createCallMediaRuntime(deps: Dependencies = {
  camera: createCameraWatchController, screen: watchController,
  start: startCamera, stop: stopCamera,
  text: () => callMessages().screenShare, notify: notice => void toast.show(notice),
}) {
  let session: CallMediaSession | null = null;
  let lease: object | null = null;
  let intent: CameraIntent | null = null;
  let capture: (() => void) | null = null;
  let stopCapture: (() => Promise<void>) | null = null;
  let captureCleanup = Promise.resolve();
  let visible = false;
  let backgroundStopped = false;
  let stageShown = true;
  const stageHolds = new Map<object, string>();
  let receiveLimit = 1;
  let page = 0;
  let preparedPage: string | null = null;
  let screen: StreamPeer | null = null;
  let screenOpened = false;
  let releaseScreen: (() => void) | null = null;
  let revision = 0;
  let work = Promise.resolve();
  let retiring: Promise<unknown>[] = [];
  let snapshot: CallMediaSnapshot = { mode: "cameras", page: 0, pages: 1, cameras: [] };
  const listeners = new Set<() => void>();
  const watches = new Map<string, OwnedWatch>();
  const notify = () => { for (const listener of [...listeners]) listener(); };
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const stopWatch = (controller: WatchController) => {
    const stopping = controller.stop();
    return Promise.all([stopping, controller.drained()]);
  };

  const stopScreen = () => {
    screenOpened = false;
    return stopWatch(deps.screen);
  };

  const authorized = (peer: StreamPeer) => session?.participants.some(
    candidate => mediaPeerKey(candidate) === mediaPeerKey(peer),
  ) === true;
  const publish = () => {
    snapshot = { ...snapshot, cameras: [...watches.values()].map(
      ({ peer, generation, controller, reason, active }) => ({ peer, generation, controller,
        reason: reason ?? (active || generation === null ? null : "unavailable" as const) }),
    ) };
    notify();
  };
  const retire = (watch: OwnedWatch) => {
    watch.unsubscribe();
    retiring.push(stopWatch(watch.controller));
  };

  function fail(watch: OwnedWatch, reason: WatchEndedReason) {
    if (watches.get(mediaPeerKey(watch.peer)) !== watch || watch.reason !== null) return;
    watch.reason = reason;
    watch.active = false;
    retire(watch);
    if (visible && session?.current()) {
      const notice = watchEndedNotice(deps.text(), reason);
      deps.notify({ ...notice, key: `${notice.key}:${mediaPeerKey(watch.peer)}:${watch.generation}` });
    }
    sync();
  }

  function observe(watch: OwnedWatch) {
    const state = watch.controller.getState();
    if (watch.reason !== null || watches.get(mediaPeerKey(watch.peer)) !== watch) return;
    if (state.overloaded) {
      receiveLimit = Math.max(1, receiveLimit - 1);
      fail(watch, "decode_failed");
    } else if (state.ended && !["stream_ended", "not_live", "app_locked"].includes(state.ended.reason)) {
      fail(watch, state.ended.reason);
    }
  }

  function openCameras() {
    let room = receiveLimit - [...watches.values()].filter(watch => watch.active).length;
    for (const watch of watches.values()) {
      if (room === 0 || watch.active || watch.reason !== null || watch.generation === null) continue;
      room--;
      watch.active = true;
      watch.unsubscribe = watch.controller.subscribe(() => observe(watch));
      void watch.controller.watch(watch.peer).then(result => {
        if (!result.ok && result.reason !== "cancelled") {
          fail(watch, result.code === "screen_share_decode_failed" ? "decode_failed" : "unavailable");
        }
      }, () => fail(watch, "unavailable"));
    }
  }

  function observeScreen() {
    const state = deps.screen.getState();
    if (!screen) return;
    if (state.phase === "watching") screenOpened = true;
    // A terminal screen returns to the selected camera page; only a new Watch may retry.
    if (state.ended || (screenOpened && state.phase === "idle")) {
      if (state.ended && visible && session?.current()) {
        deps.notify(watchEndedNotice(deps.text(), state.ended.reason));
      }
      screen = null;
      screenOpened = false;
      sync();
    }
  }

  function sync() {
    const mine = ++revision;
    const shown = stageShown || [...stageHolds.values()].includes(session?.requestKey ?? "");
    const selectedScreen = screen;
    if (selectedScreen && (!authorized(selectedScreen) || session?.streams.some(stream =>
      mediaPeerKey(stream.sharer) === mediaPeerKey(selectedScreen) && stream.info.source === "camera"))) {
      screen = null;
    }
    const selected = session === null ? { streams: [], page: 0, pages: 1 }
      : cameraPage(session.streams, session.participants, session.cap, page, session.cameraHints);
    page = selected.page;
    const cameras = visible && shown && session?.ready && session.current() && screen === null
      ? selected.streams : [];
    const wanted = new Map(cameras.map(stream => [mediaPeerKey(stream.sharer), stream]));
    for (const [key, watch] of watches) {
      const next = wanted.get(key);
      if (next && (next.generation === watch.generation || watch.generation === null)) {
        watch.generation = next.generation;
        continue;
      }
      watches.delete(key);
      retire(watch);
    }
    const showing = deps.screen.getState().sharer;
    if (screen === null || !visible || !shown || !session?.ready || !session.current() ||
      showing === null || mediaPeerKey(showing) !== mediaPeerKey(screen)) {
      retiring.push(stopScreen());
    }
    snapshot = { ...snapshot, mode: screen === null ? "cameras" : "screen",
      page, pages: selected.pages };
    publish();
    const stopping = retiring;
    retiring = [];
    work = work.then(async () => {
      await Promise.all(stopping);
      if (mine !== revision) return;
      if (session?.prepareReception) {
        const peers = cameras.map(camera => camera.sharer);
        const key = `${session.key}:${peers.map(mediaPeerKey).join(",")}`;
        if (preparedPage !== key) { await session.prepareReception(peers); preparedPage = key; }
      }
      if (mine !== revision || !visible || !shown || !session?.ready || !session.current()) return;
      if (screen !== null) {
        if (authorized(screen)) {
          const result = await deps.screen.watch(screen);
          if (!result.ok && result.reason !== "cancelled" && mine === revision) {
            const title = watchFailureText(deps.text(), result);
            if (title) deps.notify({ tone: "warning", title, key: "screen-watch-failed" });
            screen = null;
            sync();
          }
        }
        return;
      }
      for (const [key, stream] of wanted) {
        if (watches.has(key)) continue;
        watches.set(key, { peer: stream.sharer, generation: stream.generation,
          controller: deps.camera(), reason: null, active: false, unsubscribe: () => {} });
      }
      openCameras();
      publish();
    }).catch(() => undefined);
  }

  function update(next: CallMediaSession) {
    const newlyGranted = next.granted && (session?.requestKey !== next.requestKey || !session.granted);
    session = next;
    receiveLimit = Math.min(receiveLimit, next.cap);
    const waiting = intent?.callId === next.requestKey && !intent.consumed;
    const decision = cameraIntentStep(intent, { callId: next.requestKey, ready: next.ready,
      requested: next.requested, granted: next.granted && next.mayShare },
      next.available, next.cancelled || (!visible && next.granted));
    intent = decision.intent;
    if (visible && waiting && next.ready && next.requested && next.granted &&
      next.available !== null && (!next.available || !next.mayShare)) {
      void next.synchronizeCamera?.(false).catch(() => undefined);
      deps.notify({ tone: "warning", title: deps.text().cameraFailed, key: "camera-start-failed" });
    }
    if (!visible && newlyGranted) cancelCapture();
    if (decision.start && visible && next.current()) {
      beginCapture();
    }
    if (stopCapture && (!visible || !next.ready || !next.mayShare || !next.current())) cancelCapture();
    sync();
  }
  function beginCapture() {
    const held = lease, owner = session;
    let stopping: Promise<void> | null = null;
    const stop = () => stopping ??= Promise.all([
      deps.stop(), owner?.synchronizeCamera?.(false),
    ]).then(() => undefined).catch(() => undefined);
    stopCapture = stop;
    capture = startCallCameraCapture(subscribe,
      () => held === lease && visible && session !== null && session.ready &&
        session.mayShare && session.current(), async valid => {
        await captureCleanup;
        if (valid() && owner?.synchronizeCamera) {
          try { await owner.synchronizeCamera(true); }
          catch {
            if (valid()) deps.notify({ tone: "warning", title: deps.text().cameraFailed, key: "camera-start-failed" });
            if (stopCapture === stop) {
              stopCapture = null;
              await owner.synchronizeCamera(false).catch(() => undefined);
            }
            return false;
          }
        }
        const started = valid() ? await deps.start(valid) : false;
        if (!started && stopCapture === stop) {
          stopCapture = null;
          await owner?.synchronizeCamera?.(false).catch(() => undefined);
        }
        return started;
      }, stop);
  }
  function cancelCapture(consume = true) {
    if (consume && intent !== null) intent = { ...intent, consumed: true };
    capture?.();
    capture = null;
    if (consume && !stopCapture && session?.granted) {
      captureCleanup = Promise.all([captureCleanup, session.synchronizeCamera?.(false)])
        .then(() => undefined).catch(() => undefined);
    }
    if (stopCapture) {
      captureCleanup = Promise.all([captureCleanup, stopCapture()]).then(() => undefined);
    }
    stopCapture = null;
  }

  return {
    subscribe,
    getSnapshot: () => snapshot,
    enter(next: CallMediaSession) {
      releaseScreen?.();
      releaseScreen = deps.screen.subscribe(observeScreen);
      if (session?.prepareReception) retiring.push(session.prepareReception([]).catch(() => undefined));
      preparedPage = null;
      cancelCapture(session?.granted === true || stopCapture !== null);
      for (const watch of watches.values()) retire(watch);
      watches.clear();
      retiring.push(stopScreen());
      backgroundStopped = false;
      const token = {};
      lease = token;
      page = 0;
      receiveLimit = next.cap;
      screen = null;
      screenOpened = false;
      update(next);
      return {
        update(next: CallMediaSession) { if (lease === token) update(next); },
        release() {
          if (lease !== token) return;
          releaseScreen?.();
          releaseScreen = null;
          if (session?.prepareReception) retiring.push(session.prepareReception([]).catch(() => undefined));
          preparedPage = null;
          cancelCapture(session?.granted === true || stopCapture !== null);
          backgroundStopped = false;
          session = null;
          lease = null;
          screen = null;
          sync();
        },
      };
    },
    // App visibility owns capture consent; collapsing the stage only releases reception.
    setVisible(shown: boolean) {
      if (visible === shown) return;
      visible = shown;
      if (!shown && stopCapture) backgroundStopped = true;
      if (!shown && (session?.granted || stopCapture)) cancelCapture();
      if (shown && backgroundStopped) {
        backgroundStopped = false;
        if (session?.current()) deps.notify({ tone: "info",
          title: deps.text().cameraBackground, key: "camera-background" });
      }
      sync();
    },
    holdStage(requestKey: string) {
      const token = {};
      stageHolds.set(token, requestKey); sync();
      return () => { stageHolds.delete(token); sync(); };
    },
    setStageShown(shown: boolean) { stageShown = shown; if (session) sync(); },
    setPage(next: number) { page = next; sync(); },
    active: () => session !== null,
    async watchScreen(peer: StreamPeer) {
      if (!authorized(peer)) return false;
      screenOpened = false;
      screen = peer;
      sync();
      let pending: Promise<void>;
      do { pending = work; await pending; } while (pending !== work);
      return screen !== null && mediaPeerKey(screen) === mediaPeerKey(peer) &&
        deps.screen.getState().phase === "watching";
    },
    showCameras() { screen = null; sync(); },
    requestCamera(requestKey: string) {
      if (stopCapture || session?.requestKey !== requestKey || !session.granted) return;
      intent = { callId: requestKey, consumed: false };
      update(session);
    },
    cameraOff() { cancelCapture(); return captureCleanup; },
    cameraOn() {
      cancelCapture();
      if (!visible || !session?.ready || session.cancelled || !session.mayShare ||
        !session.available || !session.current()) return;
      beginCapture();
    },
    settled: () => work,
  };
}

export type CallMediaRuntime = ReturnType<typeof createCallMediaRuntime>;

export const callMediaRuntime = createCallMediaRuntime();
callMediaRuntime.setStageShown(false);
