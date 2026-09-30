// The app lock as the UI holds it (test round 1, T30; `bridge/appLockBridge.ts`): the newest status
// the backend reported, and whether the status could be read at all. The backend owns the lock, so
// a reload or a second window reads it back; this store only keeps what was last said. Until the
// first status arrives the UI shows nothing of the app (`unknown`), as the notification owner
// treats the app as locked until the lock is known.
//
// Of two statuses the higher `seq` is newer; an older one never replaces a newer one, so a late
// read cannot undo an event that arrived before it.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppLockStatus } from "../../bridge/appLockBridge";

/**
 * What the UI shows for the lock:
 * - `unknown`: no status yet, nothing of the app shows;
 * - `failed`: the status could not be read, nothing shows and a retry is offered;
 * - `sealed`: a password is set and was not entered since the app started, so the shell has not
 *   mounted and nothing connects (the startup prompt);
 * - `locked`: the UI is locked, by hand, by the idle timer or by another window; the app stays
 *   mounted, hidden behind the lock screen;
 * - `open`: no password is set, or the app is unlocked.
 */
export type AppLockPhase = "unknown" | "failed" | "sealed" | "locked" | "open";

export interface AppLockState {
  /** The newest status; `null` until the first one arrives. */
  status: AppLockStatus | null;
  /** No status could be read after the follower's retries. */
  unreadable: boolean;
  /** Takes `status` unless a newer one is held. */
  apply(status: AppLockStatus): void;
  markUnreadable(): void;
  /** Back to reading: the retry button. */
  markReading(): void;
}

export type AppLockStore = StoreApi<AppLockState>;

export function createAppLockStore(): AppLockStore {
  return createStore<AppLockState>()((set, get) => ({
    status: null,
    unreadable: false,
    apply: (status) => {
      const current = get().status;
      if (current !== null && status.seq < current.seq) return;
      set({ status, unreadable: false });
    },
    markUnreadable: () => {
      if (get().status === null) set({ unreadable: true });
    },
    markReading: () => set({ unreadable: false }),
  }));
}

/** The app's one lock store. */
export const appLockStore: AppLockStore = createAppLockStore();

export function appLockPhaseOf(state: Pick<AppLockState, "status" | "unreadable">): AppLockPhase {
  const { status } = state;
  if (status === null) return state.unreadable ? "failed" : "unknown";
  if (status.keysSealed) return "sealed";
  return status.locked ? "locked" : "open";
}

export function useAppLockStore<Selected>(selector: (state: AppLockState) => Selected): Selected {
  return useStore(appLockStore, selector);
}

export function useAppLockPhase(): AppLockPhase {
  return useStore(appLockStore, appLockPhaseOf);
}

/** Whether the lock covers the app (anything but `open`); `true` while the status is not known. */
export function useAppLockCovers(): boolean {
  return useStore(appLockStore, (state) => appLockPhaseOf(state) !== "open");
}

/** Whether a password is set on this device; `false` while the status is not known. */
export function usePasswordSet(): boolean {
  return useStore(appLockStore, (state) => state.status?.passwordSet === true);
}

/** Whether anything of the app may show or take a key: only in the `open` phase. */
export function appLockCovers(state: AppLockState = appLockStore.getState()): boolean {
  return appLockPhaseOf(state) !== "open";
}
