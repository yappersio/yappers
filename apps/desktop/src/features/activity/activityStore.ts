import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type {
  ActivityCursorSnapshot,
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../bridge/backend";
import type { ActivityActionResult } from "./activityDeliveryModel";

export type ActivityQueryStatus =
  | "idle"
  | "loading"
  | "refreshing"
  | "ready"
  | "degraded"
  | "error";

export interface RecentActivityQueryState {
  status: ActivityQueryStatus;
  items: ActivityItemSnapshot[] | null;
  providerItems: ContentProviderActivitySnapshot[] | null;
  responseRevision: number | null;
  requestedRevision: number | null;
  errorCode: string | null;
  requestGeneration: number;
}

export interface ActivityPageQueryState {
  status: ActivityQueryStatus;
  cursor: ActivityCursorSnapshot | null;
  items: ActivityItemSnapshot[] | null;
  nextCursor: ActivityCursorSnapshot | null;
  responseRevision: number | null;
  requestedRevision: number | null;
  errorCode: string | null;
  requestGeneration: number;
}

export interface ActivityQueryState {
  recent: RecentActivityQueryState;
  page: ActivityPageQueryState;
  /** This session's exact manual results, bounded and outside all stored/wire records. */
  actionResults: Record<string, ActivityActionResult>;
  rememberAction(key: string, result: ActivityActionResult): void;
  reset(): void;
}

export type ActivityStore = StoreApi<ActivityQueryState>;

export function createActivityStore(): ActivityStore {
  return createStore<ActivityQueryState>()((set) => ({
    recent: initialRecent(),
    page: initialPage(),
    actionResults: {},
    rememberAction: (key, result) => set((state) => ({ actionResults: Object.fromEntries(
      [...Object.entries(state.actionResults).filter(([entry]) => entry !== key), [key, result]].slice(-100),
    ) })),
    reset: () => set({ recent: initialRecent(), page: initialPage(), actionResults: {} }),
  }));
}

function initialRecent(): RecentActivityQueryState {
  return {
    status: "idle",
    items: null,
    providerItems: null,
    responseRevision: null,
    requestedRevision: null,
    errorCode: null,
    requestGeneration: 0,
  };
}

function initialPage(): ActivityPageQueryState {
  return {
    status: "idle",
    cursor: null,
    items: null,
    nextCursor: null,
    responseRevision: null,
    requestedRevision: null,
    errorCode: null,
    requestGeneration: 0,
  };
}

export const activityStore = createActivityStore();

export function useActivityStore<Selected>(
  selector: (state: ActivityQueryState) => Selected,
): Selected {
  return useStore(activityStore, selector);
}
