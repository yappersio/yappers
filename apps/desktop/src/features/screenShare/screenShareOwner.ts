// The shell-level owner of screen sharing (T13, SS5 and SS6), mounted by `DesktopShell` so a share,
// a watch and their notices work on every route, not only where a stage shows. For the account it
// activates:
//
//   - once per page start, `stopOrphanedScreenShares`: a page that reloaded while Rust held a
//     share or a watch has nobody who encodes its frames or shows its stream, so they are stopped;
//   - the backend's state (`screenShareStore`): a read once the event subscription stands, and
//     every `screen-share-changed` after it -- the newest word wins, never a late read;
//   - the notices (`ScreenShareNotices`): toasts for what lowered the quality and for what ended a
//     share or a watch, held while the app lock covers the app.
//
// When it stops (another account, the shell going away) it ends this page's share and watch and
// forgets who was live in the channels it read: they belong to the account.
//
// `createScreenShareOwner` takes its collaborators the way `createScopedVoiceOwner` does, so its
// start, stop and event routing are testable without the Tauri event system.

import { useEffect, useRef } from "react";

import {
  getScreenShareState,
  listenForScreenShareChanges,
  stopOrphanedScreenShares,
  type ScreenShareState,
} from "../../bridge/screenShareBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { screenShareStore, type ScreenShareStore } from "./screenShareStore";
import { cameraPublisher, screenPublisher } from "./publishers";
import { streamers } from "./streamersStore";
import { mediaRegistry } from "./watchController";

export interface ScreenShareOwnerDependencies {
  store: ScreenShareStore;
  readState(): Promise<ScreenShareState>;
  listen(onChanged: (state: ScreenShareState) => void): Promise<() => void>;
  /** Stops what Rust holds without a session of this page; called once per page start. */
  stopOrphans(): Promise<void>;
  /** The account's screen share is over on this page: the share, the watch, what was learned. */
  endAll(): void;
}

export interface ScreenShareOwner {
  start(): void;
  stop(): void;
  /** Reads the host state again, never overwriting an event that arrived meanwhile. */
  refresh(): void;
}

export function createScreenShareOwner(
  dependencies: ScreenShareOwnerDependencies,
): ScreenShareOwner {
  let unlisteners: (() => void)[] = [];
  let generation = 0;
  let started = false;

  function readAgain(runGeneration: number, store: ScreenShareStore) {
    const since = store.getState().version;
    dependencies.readState().then(
      (state) => {
        if (generation === runGeneration) store.getState().applyRead(state, since);
      },
      () => undefined,
    );
  }

  function stop() {
    generation += 1;
    for (const unlisten of unlisteners) unlisten();
    unlisteners = [];
    if (started) dependencies.endAll();
    started = false;
  }

  function start() {
    stop();
    started = true;
    const runGeneration = generation;
    const { store } = dependencies;
    store.getState().reset();
    dependencies.stopOrphans().catch(() => undefined);
    dependencies
      .listen((state) => {
        if (generation === runGeneration) store.getState().applyEvent(state);
      })
      .then((unlisten) => {
        if (generation !== runGeneration) {
          unlisten();
          return;
        }
        unlisteners.push(unlisten);
        readAgain(runGeneration, store);
      })
      .catch(() => undefined);
  }

  function refresh() {
    if (!started) return;
    readAgain(generation, dependencies.store);
  }

  return { start, stop, refresh };
}

/** Whether this page start's orphans were handled: they are asked about once, not per account. */
let orphansHandled = false;

const productionDependencies: ScreenShareOwnerDependencies = {
  store: screenShareStore,
  readState: getScreenShareState,
  listen: listenForScreenShareChanges,
  async stopOrphans() {
    if (orphansHandled) return;
    await stopOrphanedScreenShares();
    orphansHandled = true;
  },
  endAll() {
    void mediaRegistry.stopAll();
    void screenPublisher.stop();
    void cameraPublisher.stop();
    streamers.reset();
  },
};

/** Mounts one screen share owner for the calling component's lifetime, restarted per account. */
export function useScreenShareOwner(accountId: string): void {
  const ownerRef = useRef<ScreenShareOwner | null>(null);
  ownerRef.current ??= createScreenShareOwner(productionDependencies);

  useEffect(() => {
    const owner = ownerRef.current;
    if (owner === null) return;
    owner.start();
    let hidden = document.visibilityState === "hidden";
    let lastTick = Date.now();
    const refresh = () => {
      if (document.visibilityState !== "hidden") owner.refresh();
    };
    const onVisibility = () => {
      const next = document.visibilityState === "hidden";
      if (next === hidden) return;
      hidden = next;
      if (!next) owner.refresh();
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", refresh);
    window.addEventListener("pageshow", refresh);
    // Only a phone's system freezes the page of a running app; a desktop needs no such clock.
    const timer = !isMobileRuntime() ? null : window.setInterval(() => {
      const now = Date.now();
      const nextHidden = document.visibilityState === "hidden";
      // A frozen page's timers stop; a long gap means it may have missed events while hidden.
      const resumed = now - lastTick > 2_000 || (hidden && !nextHidden);
      hidden = nextHidden;
      lastTick = now;
      if (resumed && !nextHidden) owner.refresh();
    }, 1_000);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", refresh);
      window.removeEventListener("pageshow", refresh);
      if (timer !== null) window.clearInterval(timer);
      owner.stop();
    };
  }, [accountId]);
}
