import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type {
  ActivityCursorSnapshot,
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../bridge/backend";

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
  reset(): void;
}

export type ActivityStore = StoreApi<ActivityQueryState>;

export function createActivityStore(): ActivityStore {
  return createStore<ActivityQueryState>()((set) => ({
    recent: initialRecent(),
    page: initialPage(),
    reset: () => set({ recent: initialRecent(), page: initialPage() }),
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
