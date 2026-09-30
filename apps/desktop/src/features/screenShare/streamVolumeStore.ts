// The stream volume (T13, SS7; `docs/design/screen-share.md`, "Watching"): how loud the sound of
// the stream this device watches plays, apart from every voice. Kept by the backend on this
// device (`setScreenShareStreamVolume`), which plays at it at once.
//
//   - The control shows the backend's volume, and is held until that is read (`value` is `null`).
//   - A change shows at once and never waits: a slider moves many times while one change
//     round-trips, and only the newest change waiting is sent after it.
//   - The answer of a change is the volume as the backend now holds it. A refusal goes back to
//     that and says so; the next change starts clean.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import {
  getScreenShareSettings,
  setScreenShareStreamVolume,
  type StreamVolume,
} from "../../bridge/screenShareBridge";

export interface StreamVolumeState {
  /** The backend's volume; `null` until it is read. */
  value: StreamVolume | null;
  /** A change not yet answered: what shows meanwhile. */
  pending: StreamVolume | null;
  /** The last change was refused. */
  failed: boolean;
}

export interface StreamVolumeDependencies {
  read(): Promise<StreamVolume>;
  write(volume: StreamVolume): Promise<StreamVolume>;
}

/** What the control shows: a change under way, else the backend's volume, else as sent. */
export function shownVolume(state: StreamVolumeState): StreamVolume {
  return state.pending ?? state.value ?? { gainPercent: 100, muted: false };
}

export function createStreamVolumeStore(dependencies: StreamVolumeDependencies) {
  const store = createStore<StreamVolumeState>()(() => ({
    value: null,
    pending: null,
    failed: false,
  }));
  let sending = false;
  /** Counts the changes made, so a read that was overtaken by one is not kept. */
  let changes = 0;

  return {
    store,
    /** Reads the volume; a read that fails leaves the control as it was. */
    async load(): Promise<void> {
      const seen = changes;
      try {
        const value = await dependencies.read();
        // A change made meanwhile has the last word.
        if (changes === seen) store.setState({ value });
      } catch {
        // The control stays as it was: held while the volume is not known.
      }
    },
    /** Changes the volume; nothing while it is unknown. */
    async set(volume: StreamVolume): Promise<void> {
      if (store.getState().value === null) return;
      changes += 1;
      store.setState({ pending: volume, failed: false });
      if (sending) return;
      sending = true;
      try {
        for (;;) {
          const next = store.getState().pending;
          if (next === null) return;
          let kept: StreamVolume;
          try {
            kept = await dependencies.write(next);
          } catch {
            store.setState({ pending: null, failed: true });
            return;
          }
          // A newer change that waited goes next; the one answered is done.
          const waiting = store.getState().pending;
          store.setState({ value: kept, pending: waiting === next ? null : waiting });
        }
      } finally {
        sending = false;
      }
    },
  };
}

const streamVolume = createStreamVolumeStore({
  read: async () => (await getScreenShareSettings()).streamVolume,
  write: async (volume) => (await setScreenShareStreamVolume(volume)).streamVolume,
});

/** The stream volume as the stage shows it: read when first asked, changed by `setStreamVolume`. */
export function useStreamVolume(): StreamVolumeState {
  return useStore(streamVolume.store);
}

export const loadStreamVolume = streamVolume.load;
export const setStreamVolume = streamVolume.set;
