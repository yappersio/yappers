import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppSnapshot } from "../../bridge/backend";
import { shareStructure } from "../structuralShare";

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

// One object per settled state, so a refresh that changes nothing notifies nobody.
const IDLE: RefreshState = { kind: "idle" };
const REFRESHING: RefreshState = { kind: "refreshing" };

export function createCanonicalStore(): CanonicalStore {
  return createStore<CanonicalState>()((set, get) => ({
    loadState: { kind: "loading" },
    revision: -1,
    refreshState: IDLE,
    beginStartup: () =>
      set((state) =>
        state.loadState.kind === "ready"
          ? { refreshState: REFRESHING }
          : {
              loadState: { kind: "loading" },
              refreshState: IDLE,
            },
      ),
    beginRefresh: () => set({ refreshState: REFRESHING }),
    failStartup: (code) =>
      set((state) =>
        state.loadState.kind === "ready"
          ? state
          : {
              loadState: { kind: "error", code },
              refreshState: IDLE,
            },
      ),
    failRefresh: (code) => set({ refreshState: { kind: "error", code } }),
    acceptSnapshot: (snapshot) => {
      const state = get();
      if (snapshot.revision <= state.revision) {
        if (state.refreshState !== IDLE) set({ refreshState: IDLE });
        return false;
      }
      // A new revision keeps the identity of every part it did not change (the contacts,
      // the backend facts), so their readers do not re-render.
      const previous = state.loadState.kind === "ready" ? state.loadState.snapshot : undefined;
      set({
        loadState: { kind: "ready", snapshot: shareStructure(previous, snapshot) },
        revision: snapshot.revision,
        refreshState: IDLE,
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
