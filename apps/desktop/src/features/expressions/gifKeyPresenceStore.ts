import { create } from "zustand";

import {
  gifProviderKeyClear,
  gifProviderKeyPresence,
  gifProviderKeySet,
  gifProviderKeyTest,
  type GifKeyTestOutcome,
} from "../../bridge/gifProviderBridge";

/**
 * Which providers have a saved key on this account. The picker hides the GIF
 * tab unless its provider is present, and Settings updates this store as soon
 * as a key is saved or removed. A failed read counts as absent (fail closed).
 */
export interface GifKeyPresenceState {
  present: Readonly<Record<string, boolean>>;
  loading: Readonly<Record<string, boolean>>;
  refresh(provider: string): Promise<boolean>;
  setPresent(provider: string, present: boolean): void;
  /** Tests the candidate key with one provider call; a working key is saved. */
  testAndSave(provider: string, key: string): Promise<GifKeyTestOutcome>;
  remove(provider: string): Promise<void>;
  reset(): void;
}

let generation = 0;

export const useGifKeyPresence = create<GifKeyPresenceState>((set, get) => ({
  present: {},
  loading: {},
  async refresh(provider) {
    const run = ++generation;
    set((state) => ({ loading: { ...state.loading, [provider]: true } }));
    let present = false;
    try {
      present = await gifProviderKeyPresence(provider);
    } catch {
      present = false;
    }
    if (run === generation) {
      set((state) => ({
        present: { ...state.present, [provider]: present },
        loading: { ...state.loading, [provider]: false },
      }));
    }
    return present;
  },
  setPresent(provider, present) {
    set((state) => ({
      present: { ...state.present, [provider]: present },
      loading: { ...state.loading, [provider]: false },
    }));
  },
  async testAndSave(provider, key) {
    const outcome = await gifProviderKeyTest(provider, key);
    if (outcome === "ok") {
      await gifProviderKeySet(provider, key);
      get().setPresent(provider, true);
    }
    return outcome;
  },
  async remove(provider) {
    await gifProviderKeyClear(provider);
    get().setPresent(provider, false);
  },
  reset() {
    generation += 1;
    set({ present: {}, loading: {} });
  },
}));

/** Whether `provider` has a saved key; unknown providers are absent. */
export function gifKeyPresent(
  present: Readonly<Record<string, boolean>>,
  provider: string,
): boolean {
  return present[provider] === true;
}
