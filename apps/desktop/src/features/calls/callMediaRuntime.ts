import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import { startCamera, stopCamera } from "../screenShare/cameraActions";
import { createCameraWatchController, watchController,
  type WatchController } from "../screenShare/watchController";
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
export interface CameraWatch { peer: StreamPeer; generation: string; controller: WatchController }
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
}) {
  let session: CallMediaSession | null = null;
  let lease: object | null = null;
  let intent: CameraIntent | null = null;
  let capture: (() => void) | null = null;
  let stopCapture: (() => Promise<void>) | null = null;
  let captureCleanup = Promise.resolve();
  let visible = false;
  let page = 0;
  let screen: StreamPeer | null = null;
  let revision = 0;
  let work = Promise.resolve();
  let retiring: Promise<unknown>[] = [];
  let snapshot: CallMediaSnapshot = { mode: "cameras", page: 0, pages: 1, cameras: [] };
  const listeners = new Set<() => void>();
  const watches = new Map<string, CameraWatch>();
  const notify = () => { for (const listener of [...listeners]) listener(); };
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const stopWatch = (controller: WatchController) => {
    const stopping = controller.stop();
    return Promise.all([stopping, controller.drained()]);
  };

  function sync() {
    const mine = ++revision;
    const selected = session === null ? { streams: [], page: 0, pages: 1 }
      : cameraPage(session.streams, session.participants, session.cap, page);
    page = selected.page;
    const cameras = visible && session?.ready && session.current() && screen === null
      ? selected.streams : [];
    const wanted = new Map(cameras.map(s => [mediaPeerKey(s.sharer), s]));
    const stopping = retiring;
    retiring = [];
    for (const [key, watch] of watches) {
      if (wanted.get(key)?.info.generation === watch.generation) continue;
      watches.delete(key);
      stopping.push(stopWatch(watch.controller));
    }
    // Stop attempts now, then await them before opening the other receive mode.
    const showing = deps.screen.getState().sharer;
    if (screen === null || !visible || !session?.ready || !session.current() ||
      showing === null || mediaPeerKey(showing) !== mediaPeerKey(screen)) {
      stopping.push(stopWatch(deps.screen));
    }
    snapshot = { mode: screen === null ? "cameras" : "screen",
      page, pages: selected.pages, cameras: [...watches.values()] };
    notify();
    work = work.then(async () => {
      await Promise.all(stopping);
      if (mine !== revision || !visible || !session?.ready || !session.current()) return;
      if (screen !== null) {
        await deps.screen.watch(screen);
        return;
      }
      for (const [key, stream] of wanted) {
        if (watches.has(key)) continue;
        const controller = deps.camera();
        watches.set(key, { peer: stream.sharer, generation: stream.info.generation, controller });
        void controller.watch(stream.sharer).catch(() => undefined);
      }
      snapshot = { ...snapshot, cameras: [...watches.values()] };
      notify();
    }).catch(() => undefined);
  }

  function update(next: CallMediaSession) {
    session = next;
    const decision = cameraIntentStep(intent, { callId: next.key, ready: next.ready,
      requested: next.granted, granted: next.granted && next.mayShare }, next.available);
    intent = decision.intent;
    if (decision.start && next.current()) {
      beginCapture();
    }
    if (stopCapture && (!next.ready || !next.mayShare || !next.current())) cancelCapture();
    sync();
  }
  function beginCapture() {
    const held = lease;
    let stopping: Promise<void> | null = null;
    const stop = () => stopping ??= deps.stop().catch(() => undefined);
    stopCapture = stop;
    capture = startCallCameraCapture(subscribe,
      () => held === lease && session !== null && session.ready &&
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
      retiring.push(...[...watches.values()].map(watch => stopWatch(watch.controller)));
      watches.clear();
      retiring.push(stopWatch(deps.screen));
      const token = {};
      lease = token;
      intent = null;
      page = 0;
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
    setVisible(shown: boolean) { visible = shown; sync(); },
    setPage(next: number) { page = next; sync(); },
    watchScreen(peer: StreamPeer) {
      if (!session?.participants.some(p => mediaPeerKey(p) === mediaPeerKey(peer))) return;
      screen = peer;
      sync();
    },
    showCameras() { screen = null; sync(); },
    cameraOff: cancelCapture,
    cameraOn() {
      cancelCapture();
      if (!session?.ready || !session.mayShare || !session.available || !session.current()) return;
      beginCapture();
    },
    settled: () => work,
  };
}

export type CallMediaRuntime = ReturnType<typeof createCallMediaRuntime>;

export const callMediaRuntime = createCallMediaRuntime();
