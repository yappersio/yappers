// Whether the panic prompt is on screen (test round 1, T44). The prompt renders in the lock layer
// (`features/lock/LockScreen.tsx`), above whatever the app or its lock screen shows, so this one flag
// is all the layer needs to know; the window's coming and going lives in `panicOpener.ts`.

import { useSyncExternalStore } from "react";
import { createStore, type StoreApi } from "zustand/vanilla";

export interface PanicState {
  open: boolean;
  show(): void;
  hide(): void;
}

export type PanicStore = StoreApi<PanicState>;

export function createPanicStore(): PanicStore {
  return createStore<PanicState>()((set) => ({
    open: false,
    show: () => set({ open: true }),
    hide: () => set({ open: false }),
  }));
}

/** The app's one panic prompt flag. */
export const panicStore: PanicStore = createPanicStore();

const isOpen = (): boolean => panicStore.getState().open;

/** Reads the flag; where React renders to a string (the markup tests) it reads the current one too. */
export function usePanicOpen(): boolean {
  return useSyncExternalStore(panicStore.subscribe, isOpen, isOpen);
}
