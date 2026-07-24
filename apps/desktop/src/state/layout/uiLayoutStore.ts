import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import { migrateUiLayout } from "./migrations";
import { reconcileLayoutEligibility } from "./reconcileLayout";
import {
  createDefaultUiLayout,
  type UiLayoutDocument,
} from "./schema";
import {
  createBrowserUiLayoutStorage,
  type UiLayoutStorage,
} from "./storageAdapter";

export type LayoutHydrationState = "idle" | "loading" | "ready" | "error";

export interface UiLayoutState {
  accountId: string | null;
  document: UiLayoutDocument | null;
  hydration: LayoutHydrationState;
  errorCode: string | null;
  hydrate(accountId: string): Promise<void>;
  reconcile(eligibleRefs: readonly PersistedEntityRef[]): Promise<void>;
  reset(): Promise<void>;
}

export type UiLayoutStore = StoreApi<UiLayoutState>;

export function createUiLayoutStore(storage: UiLayoutStorage): UiLayoutStore {
  let hydrationGeneration = 0;
  return createStore<UiLayoutState>()((set, get) => ({
    accountId: null,
    document: null,
    hydration: "idle",
    errorCode: null,
    async hydrate(accountId) {
      if (get().accountId === accountId && get().hydration === "ready") return;
      const generation = ++hydrationGeneration;
      set({
        accountId,
        document: null,
        hydration: "loading",
        errorCode: null,
      });
      try {
        const serialized = await storage.read(accountId);
        if (generation !== hydrationGeneration || get().accountId !== accountId) {
          return;
        }
        let parsed: UiLayoutDocument | null = null;
        if (serialized !== null) {
          try {
            parsed = migrateUiLayout(
              JSON.parse(serialized) as unknown,
              accountId,
            );
          } catch {
            parsed = null;
          }
        }
        const document = parsed ?? createDefaultUiLayout(accountId);
        if (parsed === null) {
          await storage.replace(accountId, JSON.stringify(document));
        }
        if (generation === hydrationGeneration && get().accountId === accountId) {
          set({ document, hydration: "ready", errorCode: null });
        }
      } catch {
        if (generation === hydrationGeneration && get().accountId === accountId) {
          set({
            document: createDefaultUiLayout(accountId),
            hydration: "error",
            errorCode: "ui_layout_read_failed",
          });
        }
      }
    },
    async reconcile(eligibleRefs) {
      const current = get();
      if (current.hydration !== "ready" || current.document === null) return;
      const next = reconcileLayoutEligibility(current.document, eligibleRefs);
      if (next === current.document) return;
      try {
        await storage.replace(current.accountId!, JSON.stringify(next));
        if (
          get().accountId === current.accountId &&
          get().document === current.document
        ) {
          set({ document: next, errorCode: null });
        }
      } catch {
        if (get().accountId === current.accountId) {
          set({ errorCode: "ui_layout_write_failed" });
        }
      }
    },
    async reset() {
      const accountId = get().accountId;
      if (accountId === null) return;
      const document = createDefaultUiLayout(accountId);
      try {
        await storage.remove(accountId);
        await storage.replace(accountId, JSON.stringify(document));
        if (get().accountId === accountId) {
          set({
            document,
            hydration: "ready",
            errorCode: null,
          });
        }
      } catch {
        if (get().accountId === accountId) {
          set({ errorCode: "ui_layout_write_failed" });
        }
      }
    },
  }));
}

export const uiLayoutStore = createUiLayoutStore(
  createBrowserUiLayoutStorage(),
);

export function useUiLayoutStore<Selected>(
  selector: (state: UiLayoutState) => Selected,
): Selected {
  return useStore(uiLayoutStore, selector);
}
