// The voice gate's sensitivity as the microphone test's slider sets it (test
// round 1, T27): `0..=100` percent of the level meter's scale, the level a
// sound must reach to be sent. The slider is dragged, so a change shows at
// once -- `intent` is what it asks for until the backend has caught up, and
// the slider and the meter's threshold line follow it, never a slower answer
// -- and reaches the backend one request at a time: a drag sends its values as
// they come but keeps only the newest of those that wait, and its release is
// always sent and keeps the setting across restarts.
//
// It is not one of `scopedVoiceActions.ts`'s commands, which run alone and
// disable the voice controls while they do. A request that fails leaves the
// backend's own state on show (it is read again) and says why; a later kept
// change takes the reason away.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/scopedValidation";
import {
  MAX_VOICE_INPUT_SENSITIVITY,
  scopedVoiceSetInputSensitivity,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";

import { refreshScopedVoiceState } from "./scopedVoiceActions";
import {
  nextScopedVoiceGeneration,
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceStore,
} from "./scopedVoiceStore";

export interface ScopedVoiceSensitivityState {
  /** What the slider asks for while a change is on its way; `null` when none is. */
  intent: number | null;
  /** Why the last change did not hold, until the next one is asked for. */
  errorCode: string | null;
  setIntent(intent: number | null): void;
  setError(errorCode: string | null): void;
}

export type ScopedVoiceSensitivityStore = StoreApi<ScopedVoiceSensitivityState>;

export function createScopedVoiceSensitivityStore(): ScopedVoiceSensitivityStore {
  return createStore<ScopedVoiceSensitivityState>()((set) => ({
    intent: null,
    errorCode: null,
    setIntent: (intent) => set({ intent }),
    setError: (errorCode) => set({ errorCode }),
  }));
}

export const scopedVoiceSensitivityStore = createScopedVoiceSensitivityStore();

export function useScopedVoiceSensitivityStore<Selected>(
  selector: (state: ScopedVoiceSensitivityState) => Selected,
): Selected {
  return useStore(scopedVoiceSensitivityStore, selector);
}

/** The sensitivity to show: what the slider asks for, else what the backend has. */
export function useShownInputSensitivity(): number {
  const intent = useScopedVoiceSensitivityStore((state) => state.intent);
  const kept = useScopedVoiceStore((state) => state.voice?.inputSensitivity ?? 0);
  return intent ?? kept;
}

export interface ScopedVoiceSensitivityDependencies {
  state: ScopedVoiceSensitivityStore;
  voice: ScopedVoiceStore;
  send(percent: number, commit: boolean): Promise<ScopedVoiceState>;
  /** Reads the backend's voice state into `voice` again. */
  refresh(voice: ScopedVoiceStore): Promise<void>;
}

const productionDependencies: ScopedVoiceSensitivityDependencies = {
  state: scopedVoiceSensitivityStore,
  voice: scopedVoiceStore,
  send: (percent, commit) => scopedVoiceSetInputSensitivity(percent, commit),
  refresh: (voice) => refreshScopedVoiceState(voice),
};

export interface ScopedVoiceSensitivitySender {
  /** Shows `percent` at once and sends it; `commit` keeps it across restarts. */
  set(percent: number, commit: boolean): void;
}

/** A value to send: the percent, and whether it is kept. */
interface Outgoing {
  percent: number;
  commit: boolean;
}

/** What is going on for the voice store's activation that was in place when a change began. */
interface Lane {
  activation: number;
  sending: boolean;
  waiting: Outgoing | null;
}

export function createScopedVoiceSensitivitySender(
  dependencies: ScopedVoiceSensitivityDependencies = productionDependencies,
): ScopedVoiceSensitivitySender {
  const { state, voice, send, refresh } = dependencies;
  let lane: Lane = { activation: voice.getState().activation, sending: false, waiting: null };

  /**
   * The current activation's lane: an activation that ended (an account switch, even back to the
   * same account) leaves its request to end unseen.
   */
  function laneOfActiveAccount(): Lane {
    const activation = voice.getState().activation;
    if (lane.activation !== activation) lane = { activation, sending: false, waiting: null };
    return lane;
  }

  async function run(mine: Lane, outgoing: Outgoing): Promise<void> {
    const generation = nextScopedVoiceGeneration();
    const stillActive = () => voice.getState().activation === mine.activation;
    let failed = false;
    mine.sending = true;
    try {
      const answer = await send(outgoing.percent, outgoing.commit);
      if (stillActive()) {
        voice.getState().applyVoice(generation, answer);
        // A setting that is kept leaves no reason to say an earlier change was not.
        if (outgoing.commit) state.getState().setError(null);
      }
    } catch (error) {
      if (stillActive()) {
        failed = true;
        state.getState().setError(commandErrorCode(error));
      }
    } finally {
      mine.sending = false;
      const next = mine.waiting;
      mine.waiting = null;
      if (next !== null && stillActive()) {
        void run(mine, next);
      } else if (lane === mine) {
        state.getState().setIntent(null);
        if (failed && stillActive()) void refresh(voice);
      }
    }
  }

  return {
    set(percent, commit) {
      const mine = laneOfActiveAccount();
      const clamped = Math.min(MAX_VOICE_INPUT_SENSITIVITY, Math.max(0, Math.round(percent)));
      state.getState().setError(null);
      state.getState().setIntent(clamped);
      if (mine.sending) {
        // Only the newest waits; a release is never replaced by a value of the drag.
        mine.waiting = { percent: clamped, commit: commit || mine.waiting?.commit === true };
        return;
      }
      void run(mine, { percent: clamped, commit });
    },
  };
}

export const scopedVoiceSensitivitySender = createScopedVoiceSensitivitySender();
