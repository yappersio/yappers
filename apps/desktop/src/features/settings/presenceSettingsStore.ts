// This device's presence choices (test round 1, T29e; plan slices S44f and
// S45c, ADR 0055 owner decisions 64 and 67): whether it shows when the account
// is online (and when it was last seen), and whether it sends and shows
// typing. The backend holds them, per device, in `presence-settings.json`; this
// store reads them for Settings > Privacy and writes a change through
// `set_presence_settings`, which takes both values at once.
//
// Saves are coalesced: a change made while one is out is sent when it lands,
// as the latest choice, so two quick changes never write each other back, and
// the switches show the choice being saved until the backend answers. A save
// invalidates a read that is still out, so a late read never puts an old value
// back. After every write, failed or not, the Spaces on screen read their
// presence again (`changed`): the member panel, the header's count and the link
// map follow this device's own row (`withLocalPresence`), and turning sharing off
// with no network running publishes no presence change to invalidate them.
//
// A failed save is told to the user with what this device does now, read back:
// the backend still turns off, for this run, what the change turned off
// (failing closed), so the failure can leave the choice in effect until Hub
// restarts.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { refreshWatchedSpacePresence } from "../../app/shell/spacePresence";
import { commandErrorCode } from "../../bridge/backend";
import {
  getPresenceSettings,
  setPresenceSettings,
  type PresenceSettings,
} from "../../bridge/scopedPresenceBridge";

export type PresenceSettingsPhase = "idle" | "loading" | "ready" | "error";

/**
 * How a save that failed left this device: `applied` -- the change is in effect until Hub
 * restarts, then the saved choice returns; `unchanged` -- nothing changed; `unknown` -- what
 * this device does now could not be read back.
 */
export type PresenceSaveFailure = "applied" | "unchanged" | "unknown";

export interface PresenceSettingsState {
  phase: PresenceSettingsPhase;
  /** The backend's code for the read that failed, while `phase` is `error`. */
  errorCode: string | null;
  /** What this device holds: the backend's last answer; `null` until the first read. */
  settings: PresenceSettings | null;
  /** The choice being saved, which the switches show until the backend answers; else `null`. */
  pending: PresenceSettings | null;
  /** How the last save failed; cleared by the next change. */
  saveFailure: PresenceSaveFailure | null;
  saveErrorCode?: string | null;
  /** Reads the settings (again, when they were read before). */
  load(): Promise<void>;
  /** Changes some of the choices and saves them. Ignored until the first read. */
  update(patch: Partial<PresenceSettings>): void;
}

export interface PresenceSettingsDependencies {
  read(): Promise<PresenceSettings>;
  write(settings: PresenceSettings): Promise<PresenceSettings>;
  /** A write ended, whichever way: the Spaces on screen may show this device out of date. */
  changed(): void;
}

export type PresenceSettingsStore = StoreApi<PresenceSettingsState>;

function same(a: PresenceSettings, b: PresenceSettings): boolean {
  return a.shareStatus === b.shareStatus && a.typingIndicators === b.typingIndicators;
}

export function createPresenceSettingsStore(
  dependencies: PresenceSettingsDependencies,
): PresenceSettingsStore {
  return createStore<PresenceSettingsState>()((set, get) => {
    // Bumped by every read and every change, so only the newest read may answer.
    let reads = 0;
    let saving = false;

    async function save(): Promise<void> {
      if (saving) return;
      saving = true;
      try {
        for (;;) {
          const request = get().pending;
          if (request === null) return;
          let saved: PresenceSettings;
          try {
            saved = await dependencies.write(request);
          } catch (error) {
            set({ saveErrorCode: commandErrorCode(error) });
            dependencies.changed();
            await failed();
            return;
          }
          dependencies.changed();
          set({ settings: saved });
          const latest = get().pending;
          if (latest === null || same(latest, request)) {
            set({ pending: null });
            return;
          }
        }
      } finally {
        saving = false;
      }
    }

    /** A save failed: what this device does now decides what the user is told. */
    async function failed(): Promise<void> {
      const before = get().settings;
      let now: PresenceSettings | null;
      try {
        now = await dependencies.read();
      } catch {
        now = null;
      }
      set({
        pending: null,
        settings: now ?? before,
        saveFailure:
          now === null ? "unknown" : before !== null && same(now, before) ? "unchanged" : "applied",
      });
    }

    return {
      phase: "idle",
      errorCode: null,
      settings: null,
      pending: null,
      saveFailure: null,
      async load() {
        const generation = ++reads;
        if (get().phase !== "ready") set({ phase: "loading", errorCode: null });
        try {
          const settings = await dependencies.read();
          if (generation !== reads) return;
          // A save that is out answers with the newer value.
          set({ phase: "ready", errorCode: null, ...(saving ? {} : { settings }),
            // A current successful read resolves uncertainty about the live preference.
            ...(get().saveFailure === "unknown" ? { saveFailure: null } : {}),
          });
        } catch (error) {
          if (generation !== reads) return;
          // A read that fails behind a page already showing the settings changes nothing.
          if (get().phase !== "ready") set({ phase: "error", errorCode: commandErrorCode(error) });
        }
      },
      update(patch) {
        const { settings, pending } = get();
        if (settings === null) return;
        const base = pending ?? settings;
        const next: PresenceSettings = {
          shareStatus: patch.shareStatus ?? base.shareStatus,
          typingIndicators: patch.typingIndicators ?? base.typingIndicators,
        };
        if (same(base, next)) return;
        reads += 1;
        set({ pending: next, saveFailure: null, saveErrorCode: null });
        void save();
      },
    };
  });
}

export const presenceSettingsStore: PresenceSettingsStore = createPresenceSettingsStore({
  read: getPresenceSettings,
  write: setPresenceSettings,
  changed: refreshWatchedSpacePresence,
});

export function usePresenceSettings<Selected>(
  selector: (state: PresenceSettingsState) => Selected,
): Selected {
  return useStore(presenceSettingsStore, selector);
}
