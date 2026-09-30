// The microphone test as the voice settings show it (test round 1, T27): how
// the backend says the test stands, the input level it last reported, and
// the one command in flight with its refusal. `scopedVoiceMicTest.ts` is the
// only writer.
//
// The level moves about twenty times a second, so nothing subscribes to it
// through React: the level meter writes it to its own element
// (`ScopedVoiceLevelMeter.tsx`). A status lands only when no newer one
// already has, so a slow command's answer never overwrites an event's.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedVoiceLevel, ScopedVoiceMicTest } from "../../bridge/scopedVoiceBridge";

/** The test as it stands before it is asked for, and after it is turned off. */
export const MIC_TEST_OFF: ScopedVoiceMicTest = {
  active: false,
  hearing: false,
  source: null,
  error: null,
};

/** No sound, the gate closed. */
export const NO_MIC_LEVEL: ScopedVoiceLevel = { level: 0, open: false };

export interface ScopedVoiceMicTestState {
  status: ScopedVoiceMicTest;
  /** The newest generation whose status has landed. */
  appliedGeneration: number;
  level: ScopedVoiceLevel;
  /** The last command's typed refusal, until the next command starts. */
  errorCode: string | null;
  /** A command is running; the test's controls wait for it. */
  pending: boolean;
  applyStatus(generation: number, status: ScopedVoiceMicTest): void;
  setLevel(level: ScopedVoiceLevel): void;
  begin(): void;
  finish(errorCode: string | null): void;
  reset(): void;
}

export type ScopedVoiceMicTestStore = StoreApi<ScopedVoiceMicTestState>;

export function createScopedVoiceMicTestStore(): ScopedVoiceMicTestStore {
  return createStore<ScopedVoiceMicTestState>()((set) => ({
    status: MIC_TEST_OFF,
    appliedGeneration: 0,
    level: NO_MIC_LEVEL,
    errorCode: null,
    pending: false,
    applyStatus: (generation, status) =>
      set((state) =>
        generation > state.appliedGeneration
          ? {
              status,
              appliedGeneration: generation,
              level: status.active ? state.level : NO_MIC_LEVEL,
            }
          : state,
      ),
    // A level lands only while the test runs: one arriving after it was turned off is stale.
    setLevel: (level) => set((state) => (state.status.active ? { level } : state)),
    begin: () => set({ pending: true, errorCode: null }),
    finish: (errorCode) => set({ pending: false, errorCode }),
    // The generation keeps counting: only newer statuses land, before and after.
    reset: () =>
      set({ status: MIC_TEST_OFF, level: NO_MIC_LEVEL, errorCode: null, pending: false }),
  }));
}

export const scopedVoiceMicTestStore = createScopedVoiceMicTestStore();

export function useScopedVoiceMicTestStore<Selected>(
  selector: (state: ScopedVoiceMicTestState) => Selected,
): Selected {
  return useStore(scopedVoiceMicTestStore, selector);
}
