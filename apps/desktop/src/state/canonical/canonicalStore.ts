import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppSnapshot } from "../../bridge/backend";

export type LoadState =
  | { kind: "loading" }
  | { kind: "ready"; snapshot: AppSnapshot }
  | { kind: "error"; code: string };

export type RefreshState =
  | { kind: "idle" }
  | { kind: "refreshing" }
  | { kind: "error"; code: string };

export interface CanonicalState {
  loadState: LoadState;
  revision: number;
  refreshState: RefreshState;
  beginStartup(): void;
  beginRefresh(): void;
  failStartup(code: string): void;
  failRefresh(code: string): void;
  acceptSnapshot(snapshot: AppSnapshot): boolean;
}

export type CanonicalStore = StoreApi<CanonicalState>;

export function createCanonicalStore(): CanonicalStore {
  return createStore<CanonicalState>()((set, get) => ({
    loadState: { kind: "loading" },
    revision: -1,
    refreshState: { kind: "idle" },
    beginStartup: () =>
      set((state) =>
        state.loadState.kind === "ready"
          ? { refreshState: { kind: "refreshing" } }
          : {
              loadState: { kind: "loading" },
              refreshState: { kind: "idle" },
            },
      ),
    beginRefresh: () => set({ refreshState: { kind: "refreshing" } }),
    failStartup: (code) =>
      set((state) =>
        state.loadState.kind === "ready"
          ? state
          : {
              loadState: { kind: "error", code },
              refreshState: { kind: "idle" },
            },
      ),
    failRefresh: (code) => set({ refreshState: { kind: "error", code } }),
    acceptSnapshot: (snapshot) => {
      if (snapshot.revision <= get().revision) {
        set({ refreshState: { kind: "idle" } });
        return false;
      }
      set({
        loadState: { kind: "ready", snapshot },
        revision: snapshot.revision,
        refreshState: { kind: "idle" },
      });
      return true;
    },
  }));
}

export const canonicalStore = createCanonicalStore();

export function useCanonicalStore<Selected>(
  selector: (state: CanonicalState) => Selected,
): Selected {
  return useStore(canonicalStore, selector);
}
