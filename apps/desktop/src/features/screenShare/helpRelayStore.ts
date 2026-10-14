// "Help relay calls and streams" (T13, SS6; `docs/design/screen-share.md`, "Fan-out and the relay tree"): the
// setting in Settings > Voice that lets this device pass the streams it watches on to other
// viewers. On by default, kept by the backend on this device (`setScreenShareHelpRelay`).
//
//   - The switch shows the backend's answer: the default, on, until it is read, when it cannot be
//     changed (`value` is `null`).
//   - A change shows at once and holds the switch while it round-trips; a second change meanwhile
//     is ignored. A refusal snaps the switch back and says so; the next change starts clean.
//   - The answer of the change carries the setting as the backend now holds it, and that is what
//     shows -- not what was asked.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { getScreenShareSettings, setScreenShareHelpRelay } from "../../bridge/screenShareBridge";
import { commandErrorCode } from "../../bridge/commandErrors";

export interface HelpRelayState {
  /** The backend's setting; `null` until it is read. */
  value: boolean | null;
  /** What a change under way asked for. */
  requested: boolean | null;
  /** The last change was refused. */
  failed: boolean;
  errorCode?: string | null;
}

export interface HelpRelayDependencies {
  read(): Promise<boolean>;
  write(enabled: boolean): Promise<boolean>;
}

export function createHelpRelayStore(dependencies: HelpRelayDependencies) {
  const store = createStore<HelpRelayState>()(() => ({
    value: null,
    requested: null,
    failed: false,
  }));

  return {
    store,
    /** Reads the setting once; a read that fails leaves the switch held. */
    async load(): Promise<void> {
      try {
        const value = await dependencies.read();
        // A change that started meanwhile has the last word.
        if (store.getState().requested === null) store.setState({ value });
      } catch {
        // The switch stays held: the setting is not known.
      }
    },
    /** Changes the setting; nothing while the setting is unknown or a change is under way. */
    async set(enabled: boolean): Promise<void> {
      const { value, requested } = store.getState();
      if (value === null || requested !== null) return;
      store.setState({ requested: enabled, failed: false, errorCode: null });
      try {
        const kept = await dependencies.write(enabled);
        store.setState({ value: kept, requested: null });
      } catch (error) {
        store.setState({ requested: null, failed: true, errorCode: commandErrorCode(error) });
      }
    },
  };
}

const helpRelay = createHelpRelayStore({
  read: async () => (await getScreenShareSettings()).helpRelay,
  write: async (enabled) => (await setScreenShareHelpRelay(enabled)).helpRelay,
});

/** The setting as Settings > Voice shows it: read when first asked, changed by `setHelpRelay`. */
export function useHelpRelay(): HelpRelayState {
  return useStore(helpRelay.store);
}

export const loadHelpRelay = helpRelay.load;
export const setHelpRelay = helpRelay.set;
