// Owner-approved activity status (2026-11-30): this device's settings, the
// live preview and the 15-second sampler. The backend does the detection and
// matching; this store only reads and writes its parsed answers.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/backend";
import {
  activityStatusStop,
  activityStatusTick,
  getActivityCatalog,
  getActivitySettings,
  getActivityStatus,
  setActivitySettings,
  type ActivityCatalogEntry,
  type ActivitySettings,
  type ActivityStatusView,
} from "../../bridge/activityStatusBridge";

export const ACTIVITY_DETECT_INTERVAL_MS = 15_000;

export type ActivitySettingsPhase = "idle" | "loading" | "ready" | "error";

export interface ActivityStatusState {
  phase: ActivitySettingsPhase;
  errorCode: string | null;
  settings: ActivitySettings | null;
  /** The choice being saved, shown until the backend answers. */
  pending: ActivitySettings | null;
  status: ActivityStatusView | null;
  catalog: ActivityCatalogEntry[];
  catalogError: boolean;
  load(): Promise<void>;
  update(patch: Partial<ActivitySettings>): void;
  checkNow(): Promise<void>;
  tick(): Promise<void>;
  stop(): Promise<void>;
}

export interface ActivityStatusDependencies {
  readSettings(): Promise<ActivitySettings>;
  writeSettings(settings: ActivitySettings): Promise<ActivitySettings>;
  readStatus(): Promise<ActivityStatusView>;
  tick(): Promise<ActivityStatusView>;
  stop(): Promise<void>;
  readCatalog(): Promise<ActivityCatalogEntry[]>;
}

export type ActivityStatusStore = StoreApi<ActivityStatusState>;

export function createActivityStatusStore(
  dependencies: ActivityStatusDependencies,
): ActivityStatusStore {
  return createStore<ActivityStatusState>()((set, get) => {
    let reads = 0;
    let saving = false;

    async function save(): Promise<void> {
      if (saving) return;
      saving = true;
      try {
        for (;;) {
          const request = get().pending;
          if (request === null) return;
          try {
            const saved = await dependencies.writeSettings(request);
            set({ settings: saved });
            const latest = get().pending;
            if (latest === null || sameSettings(latest, request)) {
              set({ pending: null });
              return;
            }
          } catch (error) {
            set({ pending: null, errorCode: commandErrorCode(error) });
            // The backend applies the safe part of a failed change; read it back.
            try {
              const now = await dependencies.readSettings();
              set({ settings: now });
            } catch {
              // Keep the last known settings; the error is already shown.
            }
            return;
          }
        }
      } finally {
        saving = false;
      }
    }

    return {
      phase: "idle",
      errorCode: null,
      settings: null,
      pending: null,
      status: null,
      catalog: [],
      catalogError: false,
      async load() {
        const generation = ++reads;
        if (get().phase !== "ready") set({ phase: "loading", errorCode: null });
        try {
          const [settings, status, catalog] = await Promise.all([
            dependencies.readSettings(),
            dependencies.readStatus().catch(() => null),
            dependencies.readCatalog().catch(() => null),
          ]);
          if (generation !== reads) return;
          set({
            phase: "ready",
            errorCode: null,
            settings,
            status,
            ...(catalog === null ? { catalogError: true } : { catalog, catalogError: false }),
          });
        } catch (error) {
          if (generation !== reads) return;
          if (get().phase !== "ready") {
            set({ phase: "error", errorCode: commandErrorCode(error) });
          }
        }
      },
      update(patch) {
        const { settings, pending } = get();
        if (settings === null) return;
        const next: ActivitySettings = { ...(pending ?? settings), ...patch };
        if (sameSettings(pending ?? settings, next)) return;
        reads += 1;
        set({ settings: next, pending: next, errorCode: null });
        void save();
      },
      async checkNow() {
        try {
          const status = await dependencies.tick();
          set({ status });
        } catch (error) {
          set({ errorCode: commandErrorCode(error) });
        }
      },
      async tick() {
        if (get().settings?.enabled !== true) return;
        try {
          const status = await dependencies.tick();
          set({ status });
        } catch {
          // A sample that fails keeps the last preview and changes nothing.
        }
      },
      async stop() {
        try {
          await dependencies.stop();
          set({ status: null });
        } catch {
          // The backend also clears on shutdown.
        }
      },
    };
  });
}

function sameSettings(a: ActivitySettings, b: ActivitySettings): boolean {
  return a.enabled === b.enabled &&
    a.shareWith === b.shareWith &&
    a.shareMusic === b.shareMusic &&
    sameList(a.spaceIds, b.spaceIds) &&
    sameList(a.hiddenApps, b.hiddenApps) &&
    a.customApps.length === b.customApps.length &&
    a.customApps.every((entry, index) => {
      const other = b.customApps[index];
      return other !== undefined &&
        entry.name === other.name &&
        entry.kind === other.kind &&
        entry.executable === other.executable;
    });
}

function sameList(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

export const activityStatusStore: ActivityStatusStore = createActivityStatusStore({
  readSettings: getActivitySettings,
  writeSettings: setActivitySettings,
  readStatus: getActivityStatus,
  tick: activityStatusTick,
  stop: activityStatusStop,
  readCatalog: getActivityCatalog,
});

export function useActivityStatus<Selected>(
  selector: (state: ActivityStatusState) => Selected,
): Selected {
  return useStore(activityStatusStore, selector);
}
