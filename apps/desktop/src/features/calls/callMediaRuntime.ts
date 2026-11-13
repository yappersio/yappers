import { createCallCameraCapture } from "./callCameraCapture";
import type { StreamPeer } from "../../bridge/screenShareBridge";
import { isCameraShare, startCamera, stopCamera } from "../screenShare/cameraActions";
import { shareController } from "../screenShare/shareController";
import { createCameraWatchController, REWATCH_JITTER_MS, watchController,
  type WatchController, type WatchEndedReason } from "../screenShare/watchController";
import { callMessages } from "../../i18n/callMessages";
import { toast } from "../../shared/ui/overlay/toast";
import { watchEndedNotice, watchFailureText,
  type ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";
import { cameraIntentStep, cameraPage, fullRetryDelay, mediaPeerKey, type CameraIntent,
  type CallMediaSession, type CameraWatch, type CallMediaSnapshot } from "./callMediaModel";

interface OwnedWatch extends CameraWatch {
  active: boolean;
  unsubscribe(): void;
  /** The last wait before asking a full sharer again, while refusals follow each other. */
  fullDelay: number | null;
  retry?: ReturnType<typeof setTimeout>;
}
/** A watched screen that ended: its sharer's next screen within the minute is watched again. */
interface Restart { peer: StreamPeer; old: string[]; until: number; at?: number }
interface Dependencies {
  camera(): WatchController;
  screen: WatchController;
  start(current: () => boolean): Promise<boolean>;
  stop(): Promise<void>;
  /** This device's camera is being shared now, whoever ended it last. */
  cameraShared(): boolean;
  text(): MessageCatalog["screenShare"];
  notify(notice: ScreenShareNotice): void;
}

export function createCallMediaRuntime(deps: Dependencies = {
  camera: createCameraWatchController, screen: watchController,
  start: startCamera, stop: stopCamera,
  cameraShared: () => isCameraShare(shareController.getState()),
  text: () => callMessages().screenShare,
  notify: ({ tone, title, key }) => void toast.show({ tone, title, dedupeKey: key }),
}) {
  let session: CallMediaSession | null = null;
  let lease: object | null = null;
  let intent: CameraIntent | null = null;
  let visible = false;
  let backgroundStopped = false;
  const stageHolds = new Map<object, string>();
  let receiveLimit = 1;
  let page = 0;
  let preparedPage: string | null = null;
  let screen: StreamPeer | null = null;
  let screenOpened = false;
  /** The generation the screen watch showed, so a stream announced before its end is new. */
  let watched: string | null = null;
  /** A 1:1 call's screen generation already opened on its own (#191). */
  let autoWatched: string | null = null;
  // A share that starts again within a minute keeps its viewers; `at` spreads their asks.
  let restart: Restart | null = null;
  let restartTimer: ReturnType<typeof setTimeout> | null = null;
  let retryPrepare: ReturnType<typeof setTimeout> | null = null;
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
  const capture = createCallCameraCapture(deps, subscribe);
  const stopWatch = (controller: WatchController) => {
    const stopping = controller.stop();
    return Promise.all([stopping, controller.drained()]);
  };

  const stopScreen = () => {
    screenOpened = false;
    return stopWatch(deps.screen);
  };
  const clearTimers = () => {
    clearTimeout(restartTimer ?? undefined);
    clearTimeout(retryPrepare ?? undefined);
    restartTimer = retryPrepare = null;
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
    clearTimeout(watch.retry);
    watch.unsubscribe();
    retiring.push(stopWatch(watch.controller));
  };

  function fail(watch: OwnedWatch, reason: WatchEndedReason) {
    if (watches.get(mediaPeerKey(watch.peer)) !== watch || watch.reason !== null) return;
    const repeated = reason === "full" && watch.fullDelay !== null;
    watch.reason = reason;
    watch.active = false;
    retire(watch);
    // Asks again while the camera stays wanted; retiring it (unwanted, call over) clears this.
    if (reason === "full") {
      watch.fullDelay = fullRetryDelay(watch.fullDelay);
      watch.retry = setTimeout(() => {
        if (watches.get(mediaPeerKey(watch.peer)) !== watch) return;
        watch.reason = null;
        openCameras();
        publish();
      }, watch.fullDelay);
    }
    if (!repeated && visible && session?.current()) {
      const notice = watchEndedNotice(deps.text(), reason);
      deps.notify({ ...notice,
        key: `${notice.key}:${mediaPeerKey(watch.peer)}:${watch.generation}` });
    }
    sync();
  }

  function observe(watch: OwnedWatch) {
    const state = watch.controller.getState();
    if (watch.reason !== null || watches.get(mediaPeerKey(watch.peer)) !== watch) return;
    // Only a drawn picture proves admission: the handle opens before a sharer refuses as full.
    if (state.playing) watch.fullDelay = null;
    if (state.overloaded) {
      receiveLimit = Math.max(1, receiveLimit - 1);
      fail(watch, "decode_failed");
    } else if (state.ended &&
      !["stream_ended", "not_live", "app_locked"].includes(state.ended.reason)) {
      fail(watch, state.ended.reason);
    }
  }

  function openCameras() {
    let room = receiveLimit - [...watches.values()].filter(watch => watch.active).length;
    for (const watch of watches.values()) {
      if (room === 0 || watch.active || watch.reason !== null || watch.generation === null)
        continue;
      room--;
      watch.active = true;
      watch.unsubscribe = watch.controller.subscribe(() => observe(watch));
      void watch.controller.watch(watch.peer).then(result => {
        if (!result.ok && result.reason !== "cancelled") {
          fail(watch, result.code === "screen_share_decode_failed" ? "decode_failed" :
            "unavailable");
        }
      }, () => fail(watch, "unavailable"));
    }
  }

  function observeScreen() {
    const state = deps.screen.getState();
    if (!screen) return;
    if (state.phase === "watching") {
      screenOpened = true;
      watched = state.info?.generation ?? watched;
    }
    // A terminal screen returns to the selected camera page; only a new Watch may retry.
    if (state.ended || (screenOpened && state.phase === "idle")) {
      const reason = state.ended?.reason;
      if (reason && visible && session?.current()) {
        deps.notify(watchEndedNotice(deps.text(), reason));
      }
      restart = reason === "stream_ended" || reason === "not_live" ? { peer: screen,
        old: watched !== null ? [watched] : screenGenerations(screen),
        until: Date.now() + RESTART_WAIT_MS } : null;
      screen = null;
      screenOpened = false;
      watched = null;
      sync();
    }
  }

  function screenGenerations(peer: StreamPeer) {
    return (session?.streams ?? []).filter(stream => stream.info.source === "screen" &&
      mediaPeerKey(stream.sharer) === mediaPeerKey(peer)).map(stream => stream.info.generation);
  }

  /** `due` is the restart whose own timer runs this sync: it is due, however late or early. */
  function sync(due: Restart | null = null) {
    const mine = ++revision;
    const now = Date.now();
    // A new stream first seen late in the minute still gets its spread wait: the restart lives
    // while a timer is pending and through the sync its own timer runs.
    const back = screen === null && restart !== null &&
      (now <= restart.until || restartTimer !== null || restart === due) ? restart : null;
    restart = back;
    if (back !== null && screenGenerations(back.peer).some(g => !back.old.includes(g))) {
      // The viewers that lost the stream together do not all ask its sharer at once.
      back.at ??= now + Math.floor(Math.random() * REWATCH_JITTER_MS);
      if (now >= back.at || back === due) {
        screen = back.peer;
        restart = null;
      } else {
        // Cleared before its sync, so a stale timer's sync can arm the current restart's own.
        restartTimer ??= setTimeout(() => { restartTimer = null; sync(back); }, back.at - now);
      }
    }
    if (screen === null && restart === null && session?.autoWatchScreen === true) {
      const stream = session.streams.find(candidate => candidate.info.source === "screen" &&
        candidate.info.generation !== autoWatched);
      if (stream) {
        autoWatched = stream.info.generation;
        screen = stream.sharer;
        watched = null;
      }
    }
    const shown = [...stageHolds.values()].includes(session?.requestKey ?? "");
    const selectedScreen = screen;
    if (selectedScreen && (!authorized(selectedScreen) || session?.streams.some(stream =>
      mediaPeerKey(stream.sharer) === mediaPeerKey(selectedScreen) &&
      stream.info.source === "camera"))) {
      screen = null;
    }
    const selected = session === null ? { streams: [], page: 0, pages: 1 }
      : cameraPage(session.streams, session.participants, session.cap, page,
        session.cameraHints, session.self);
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
    const showing = deps.screen.getState();
    if ((showing.sharer !== null || showing.phase !== "idle") && (screen === null || !visible ||
      !shown || !session?.ready || !session.current() || showing.sharer === null ||
      mediaPeerKey(showing.sharer) !== mediaPeerKey(screen))) {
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
      await receive(mine, shown, cameras, wanted);
    }).catch(() => undefined);
  }

  async function receive(mine: number, shown: boolean,
    cameras: readonly { sharer: StreamPeer }[],
    wanted: ReadonlyMap<string, { sharer: StreamPeer; generation: string | null }>) {
    let prepared = true;
    if (session?.prepareReception) {
      const peers = cameras.map(camera => camera.sharer);
      const key = `${session.key}:${peers.map(mediaPeerKey).join(",")}`;
      if (preparedPage !== key) {
        prepared = await session.prepareReception(peers).then(() => true, () => false);
        if (prepared) preparedPage = key;
        // A page the hub refused shows its cameras as unavailable and is asked for again.
        else if (mine === revision) {
          retryPrepare ??= setTimeout(() => { retryPrepare = null; sync(); }, PREPARE_RETRY_MS);
        }
      }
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
        controller: deps.camera(), reason: null, active: false, unsubscribe: () => {},
        fullDelay: null });
    }
    if (prepared) openCameras();
    publish();
  }

  function update(next: CallMediaSession) {
    const newlyGranted = next.granted &&
      (session?.requestKey !== next.requestKey || !session.granted);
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
  function cancelCapture(consume = true) {
    if (consume && intent !== null) intent = { ...intent, consumed: true };
    capture.stop(consume && session?.granted ? session : null);
  }

  return {
    subscribe,
    getSnapshot: () => snapshot,
    enter(next: CallMediaSession) {
      releaseScreen?.();
      releaseScreen = deps.screen.subscribe(observeScreen);
      clearTimers();
      if (session?.prepareReception) {
        retiring.push(session.prepareReception([]).catch(() => undefined));
      }
      preparedPage = null;
      cancelCapture(session?.granted === true || capture.active());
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
      restart = null;
      autoWatched = null;
      update(next);
      return {
        update(next: CallMediaSession) { if (lease === token) update(next); },
        release() {
          if (lease !== token) return;
          releaseScreen?.();
          releaseScreen = null;
          clearTimers();
          if (session?.prepareReception) {
            retiring.push(session.prepareReception([]).catch(() => undefined));
          }
          preparedPage = null;
          cancelCapture(session?.granted === true || capture.active());
          backgroundStopped = false;
          session = null;
          lease = null;
          screen = null;
          restart = null;
          autoWatched = null;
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
    setPage(next: number) { page = next; sync(); },
    async watchScreen(peer: StreamPeer) {
      if (!authorized(peer)) return false;
      // A share the call already selected (the 1:1 auto-watch, #191) is watched once: asking for
      // the same screen again only waits for that watch, never starts a second one (#219 review).
      const selected = screen !== null && mediaPeerKey(screen) === mediaPeerKey(peer) &&
        deps.screen.getState().ended === null;
      if (!selected) {
        screenOpened = false;
        screen = peer;
        watched = null;
        restart = null;
        sync();
      }
      let pending: Promise<void>;
      do { pending = work; await pending; } while (pending !== work);
      return screen !== null && mediaPeerKey(screen) === mediaPeerKey(peer) &&
        deps.screen.getState().phase === "watching";
    },
    showCameras() {
      if (screen !== null && session?.autoWatchScreen === true) {
        autoWatched = screenGenerations(screen)[0] ?? autoWatched;
      }
      screen = null;
      restart = null;
      sync();
    },
    requestCamera(requestKey: string) {
      if (capture.active() || session?.requestKey !== requestKey || !session.granted) return;
      intent = { callId: requestKey, consumed: false };
      update(session);
    },
    cameraOff() { cancelCapture(); return capture.drained(); },
    cameraOn() {
      cancelCapture();
      if (!visible || !session?.ready || session.cancelled || !session.mayShare ||
        !session.available || !session.current()) return;
      beginCapture();
    },
  };
}

/** How long after a watched screen ended the sharer's next screen is watched on its own. */
export const RESTART_WAIT_MS = 60_000;
const PREPARE_RETRY_MS = 15_000;

export type CallMediaRuntime = ReturnType<typeof createCallMediaRuntime>;

export const callMediaRuntime = createCallMediaRuntime();
