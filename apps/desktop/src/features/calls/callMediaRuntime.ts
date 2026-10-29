import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import { startCamera, stopCamera } from "../screenShare/cameraActions";
import { createCameraWatchController, watchController,
  type WatchController, type WatchEndedReason } from "../screenShare/watchController";
import { callMessages } from "./callMessages";
import { toast } from "../../shared/ui/overlay/toast";
import { watchEndedNotice, type ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";
import { cameraIntentStep, cameraPage, mediaPeerKey, type CameraIntent } from "./callMediaModel";

export interface CallMediaSession {
  key: string;
  ready: boolean;
  mayShare: boolean;
  granted: boolean;
  available: boolean | null;
  streams: readonly AnnouncedStream[];
  participants: readonly StreamPeer[];
  cap: 1 | 2 | 4;
  current(): boolean;
}
export interface CameraWatch {
  peer: StreamPeer; generation: string; controller: WatchController;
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
  let stageShown = true;
  let receiveLimit = 1;
  let page = 0;
  let screen: StreamPeer | null = null;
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

  const authorized = (peer: StreamPeer) => session?.participants.some(
    candidate => mediaPeerKey(candidate) === mediaPeerKey(peer),
  ) === true;
  const publish = () => {
    snapshot = { ...snapshot, cameras: [...watches.values()].map(
      ({ peer, generation, controller, reason, active }) => ({ peer, generation, controller,
        reason: reason ?? (active ? null : "unavailable" as const) }),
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
      if (room === 0 || watch.active || watch.reason !== null) continue;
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

  function sync() {
    const mine = ++revision;
    if (screen && !authorized(screen)) screen = null;
    const selected = session === null ? { streams: [], page: 0, pages: 1 }
      : cameraPage(session.streams, session.participants, session.cap, page);
    page = selected.page;
    const cameras = visible && stageShown && session?.ready && session.current() && screen === null
      ? selected.streams : [];
    const wanted = new Map(cameras.map(stream => [mediaPeerKey(stream.sharer), stream]));
    for (const [key, watch] of watches) {
      if (wanted.get(key)?.info.generation === watch.generation) continue;
      watches.delete(key);
      retire(watch);
    }
    const showing = deps.screen.getState().sharer;
    if (screen === null || !visible || !stageShown || !session?.ready || !session.current() ||
      showing === null || mediaPeerKey(showing) !== mediaPeerKey(screen)) {
      retiring.push(stopWatch(deps.screen));
    }
    snapshot = { ...snapshot, mode: screen === null ? "cameras" : "screen",
      page, pages: selected.pages };
    publish();
    const stopping = retiring;
    retiring = [];
    work = work.then(async () => {
      await Promise.all(stopping);
      if (mine !== revision || !visible || !stageShown || !session?.ready || !session.current()) return;
      if (screen !== null) {
        if (authorized(screen)) await deps.screen.watch(screen);
        return;
      }
      for (const [key, stream] of wanted) {
        if (watches.has(key)) continue;
        watches.set(key, { peer: stream.sharer, generation: stream.info.generation,
          controller: deps.camera(), reason: null, active: false, unsubscribe: () => {} });
      }
      openCameras();
      publish();
    }).catch(() => undefined);
  }

  function update(next: CallMediaSession) {
    session = next;
    receiveLimit = Math.min(receiveLimit, next.cap);
    const decision = cameraIntentStep(intent, { callId: next.key, ready: next.ready,
      requested: next.granted, granted: next.granted && next.mayShare },
      next.available, !visible && next.granted);
    intent = decision.intent;
    if (decision.start && visible && next.current()) {
      beginCapture();
    }
    if (stopCapture && (!visible || !next.ready || !next.mayShare || !next.current())) cancelCapture();
    sync();
  }
  function beginCapture() {
    const held = lease;
    let stopping: Promise<void> | null = null;
    const stop = () => stopping ??= deps.stop().catch(() => undefined);
    stopCapture = stop;
    capture = startCallCameraCapture(subscribe,
      () => held === lease && visible && session !== null && session.ready &&
        session.mayShare && session.current(), async valid => {
        await captureCleanup;
        return valid() ? deps.start(valid) : false;
      }, stop);
  }
  function cancelCapture() {
    intent = intent === null ? null : { ...intent, consumed: true };
    capture?.();
    capture = null;
    if (stopCapture) {
      captureCleanup = Promise.all([captureCleanup, stopCapture()]).then(() => undefined);
    }
    stopCapture = null;
  }

  return {
    subscribe,
    getSnapshot: () => snapshot,
    enter(next: CallMediaSession) {
      cancelCapture();
      for (const watch of watches.values()) retire(watch);
      watches.clear();
      retiring.push(stopWatch(deps.screen));
      const token = {};
      lease = token;
      intent = null;
      page = 0;
      receiveLimit = next.cap;
      screen = null;
      update(next);
      return {
        update(next: CallMediaSession) { if (lease === token) update(next); },
        release() {
          if (lease !== token) return;
          cancelCapture();
          session = null;
          lease = null;
          screen = null;
          sync();
        },
      };
    },
    // App visibility owns capture consent; collapsing the stage only releases reception.
    setVisible(shown: boolean) {
      visible = shown;
      if (!shown && (session?.granted || stopCapture)) cancelCapture();
      sync();
    },
    setStageShown(shown: boolean) { stageShown = shown; sync(); },
    setPage(next: number) { page = next; sync(); },
    watchScreen(peer: StreamPeer) {
      if (!authorized(peer)) return;
      screen = peer;
      sync();
    },
    showCameras() { screen = null; sync(); },
    cameraOff: cancelCapture,
    cameraOn() {
      cancelCapture();
      if (!visible || !session?.ready || !session.mayShare ||
        !session.available || !session.current()) return;
      beginCapture();
    },
    settled: () => work,
  };
}

export type CallMediaRuntime = ReturnType<typeof createCallMediaRuntime>;

export const callMediaRuntime = createCallMediaRuntime();
