// Keeps the lock store current (test round 1, T30): follows the backend's status (a read at start
// and every `app-lock-changed` event, `followAppLock`) and, because a read that fails is otherwise
// silent, reads it again itself until one arrives. Until the first status nothing of the app shows,
// so a status that never came would leave a blank window: after two failed reads the store says so
// (`unreadable`) and the screen offers a retry.

import type { AppLockStatus } from "../../bridge/appLockBridge";
import type { AppLockStore } from "./appLockStore";

/** How long the start waits for the follower's own read before reading again itself. */
export const STATUS_GRACE_MS = 1_500;
/** The pause between the follower's own reads while no status has arrived. */
export const STATUS_RETRY_MS = 3_000;
/** Failed reads before the store calls the status unreadable. */
export const READS_BEFORE_UNREADABLE = 2;

export interface AppLockFollowerDeps {
  store: AppLockStore;
  /** `followAppLock`: hands on each status newer than the last, until stopped. */
  follow(onStatus: (status: AppLockStatus) => void): () => void;
  read(): Promise<AppLockStatus>;
  setTimer(callback: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
}

export interface AppLockFollower {
  /** Reads the status now: the retry button, and a refusal that said the lock state changed. */
  refresh(): Promise<void>;
  stop(): void;
}

export function startAppLockFollower(deps: AppLockFollowerDeps): AppLockFollower {
  let stopped = false;
  let failures = 0;
  let timer: unknown = null;
  const known = () => deps.store.getState().status !== null;
  const stopFollowing = deps.follow((status) => deps.store.getState().apply(status));

  function clear() {
    if (timer !== null) deps.clearTimer(timer);
    timer = null;
  }

  function schedule(ms: number) {
    clear();
    timer = deps.setTimer(() => {
      timer = null;
      if (!stopped && !known()) void read();
    }, ms);
  }

  async function read(): Promise<void> {
    try {
      const status = await deps.read();
      if (stopped) return;
      failures = 0;
      deps.store.getState().apply(status);
    } catch {
      if (stopped) return;
      failures += 1;
      // A status that is known needs no rescue; the next event or read brings the newer one.
      if (known()) return;
      if (failures >= READS_BEFORE_UNREADABLE) deps.store.getState().markUnreadable();
      schedule(STATUS_RETRY_MS);
    }
  }

  schedule(STATUS_GRACE_MS);

  return {
    refresh() {
      deps.store.getState().markReading();
      return read();
    },
    stop() {
      stopped = true;
      clear();
      stopFollowing();
    },
  };
}
