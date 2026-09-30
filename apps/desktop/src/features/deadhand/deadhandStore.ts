// The deadhand as the UI holds it (test round 1, T44; `bridge/deadhandBridge.ts`): the newest status
// the backend reported, whether it could be read at all, and where the panic shortcut stands with
// the operating system. The backend owns the settings, so a reload or a second window reads them back;
// this store only keeps what was last said.
//
// Of two statuses the higher `seq` is newer; an older one never replaces a newer one, so a late read
// cannot undo an event that arrived before it.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";

/**
 * Where the panic shortcut stands: `off` (no shortcut is set), `starting` (Hub is taking it),
 * `registered` (any app's key press reaches Hub) or `unavailable` (another app holds it, or the
 * platform refused it, so pressing it does nothing).
 */
export type PanicShortcutState = "off" | "starting" | "registered" | "unavailable";

export interface DeadhandState {
  /** The newest status; `null` until the first one arrives. */
  status: DeadhandStatus | null;
  /** The status could not be read, and none is held. */
  unreadable: boolean;
  shortcut: PanicShortcutState;
  /** Takes `status` unless a newer one is held. */
  apply(status: DeadhandStatus): void;
  markUnreadable(): void;
  /** Back to reading: the retry button. */
  markReading(): void;
  setShortcut(state: PanicShortcutState): void;
}

export type DeadhandStore = StoreApi<DeadhandState>;

export function createDeadhandStore(): DeadhandStore {
  return createStore<DeadhandState>()((set, get) => ({
    status: null,
    unreadable: false,
    shortcut: "off",
    apply: (status) => {
      const current = get().status;
      if (current !== null && status.seq < current.seq) return;
      set({ status, unreadable: false });
    },
    markUnreadable: () => {
      if (get().status === null) set({ unreadable: true });
    },
    markReading: () => set({ unreadable: false }),
    setShortcut: (shortcut) => set({ shortcut }),
  }));
}

/** The app's one deadhand store. */
export const deadhandStore: DeadhandStore = createDeadhandStore();

export function useDeadhandStore<Selected>(selector: (state: DeadhandState) => Selected): Selected {
  return useStore(deadhandStore, selector);
}
