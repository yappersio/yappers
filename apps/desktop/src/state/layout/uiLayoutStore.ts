import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import {
  createDockFolder,
  moveDockEntity,
  reorderDockEntity,
  moveDockEntityToFolder,
  pinDockEntity,
  removeDockEntityFromFolder,
  renameDockFolder,
  unpinDockEntity,
  type DockMoveDirection,
} from "./dockMutations";
import { migrateUiLayout } from "./migrations";
import {
  commitMessagesAppearance,
  createMessagesCanvas,
  commitMessagesCanvas,
  deleteMessagesCanvas,
  moveMessagesCanvas,
  rememberClassicAccount,
  renameMessagesCanvas,
  selectMessagesDestination,
  type CanvasMoveDirection,
} from "./messagesMutations";
import type {
  AppearanceConfig,
  AppearanceOverrides,
  MessagesAppearanceTarget,
} from "./appearanceSchema";
import type { MessagesDestination } from "./messagesSchema";
import type { CanvasRecord } from "./messagesSchema";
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
  pin(ref: PersistedEntityRef): Promise<void>;
  unpin(ref: PersistedEntityRef): Promise<void>;
  move(ref: PersistedEntityRef, direction: DockMoveDirection): Promise<void>;
  reorder(source: PersistedEntityRef, target: PersistedEntityRef): Promise<void>;
  createFolder(folderId: string, label: string): Promise<void>;
  renameFolder(folderId: string, label: string): Promise<void>;
  moveToFolder(ref: PersistedEntityRef, folderId: string): Promise<void>;
  removeFromFolder(ref: PersistedEntityRef): Promise<void>;
  createCanvas(canvasId: string, name: string): Promise<void>;
  renameCanvas(canvasId: string, name: string): Promise<void>;
  moveCanvas(
    canvasId: string,
    direction: CanvasMoveDirection,
  ): Promise<void>;
  deleteCanvas(canvasId: string): Promise<void>;
  commitCanvas(canvasId: string, canvas: CanvasRecord): Promise<void>;
  setMessagesDestination(destination: MessagesDestination): Promise<void>;
  rememberClassicAccount(accountId: string | null): Promise<void>;
  commitAppearance(
    target: MessagesAppearanceTarget,
    appearance: AppearanceConfig | AppearanceOverrides,
  ): Promise<void>;
  retryWrite(): Promise<void>;
  reset(): Promise<void>;
}

export type UiLayoutStore = StoreApi<UiLayoutState>;

export function createUiLayoutStore(storage: UiLayoutStorage): UiLayoutStore {
  let hydrationGeneration = 0;
  let failedWrite:
    | {
        accountId: string;
        baseDocument: UiLayoutDocument;
        nextDocument: UiLayoutDocument;
      }
    | null = null;
  return createStore<UiLayoutState>()((set, get) => {
    let writeQueue = Promise.resolve();
    const commit = (
      mutation: (document: UiLayoutDocument) => UiLayoutDocument,
    ): Promise<void> => {
      const targetAccountId = get().accountId;
      const operation = writeQueue.then(async () => {
        const current = get();
        if (
          targetAccountId === null ||
          current.accountId !== targetAccountId ||
          current.hydration !== "ready" ||
          current.document === null
        ) {
          return;
        }
        if (
          failedWrite?.accountId === targetAccountId &&
          failedWrite.baseDocument === current.document
        ) {
          return;
        }
        const next = mutation(current.document);
        if (next === current.document) return;
        try {
          await storage.replace(current.accountId!, JSON.stringify(next));
          if (
            get().accountId === current.accountId &&
            get().document === current.document
          ) {
            failedWrite = null;
            set({ document: next, errorCode: null });
          }
        } catch {
          if (get().accountId === current.accountId) {
            failedWrite = {
              accountId: current.accountId!,
              baseDocument: current.document,
              nextDocument: next,
            };
            set({ errorCode: "ui_layout_write_failed" });
          }
        }
      });
      writeQueue = operation.catch(() => undefined);
      return operation;
    };
    return {
      accountId: null,
      document: null,
      hydration: "idle",
      errorCode: null,
      async hydrate(accountId) {
        if (get().accountId === accountId && get().hydration === "ready") {
          return;
        }
        const generation = ++hydrationGeneration;
        failedWrite = null;
        set({
          accountId,
          document: null,
          hydration: "loading",
          errorCode: null,
        });
        try {
          const serialized = await storage.read(accountId);
          if (
            generation !== hydrationGeneration ||
            get().accountId !== accountId
          ) {
            return;
          }
          let parsed: UiLayoutDocument | null = null;
          let migrated = false;
          if (serialized !== null) {
            try {
              const result = migrateUiLayout(
                JSON.parse(serialized) as unknown,
                accountId,
              );
              parsed = result?.document ?? null;
              migrated = result?.migrated ?? false;
            } catch {
              parsed = null;
            }
          }
          const document = parsed ?? createDefaultUiLayout(accountId);
          if (parsed === null || migrated) {
            await storage.replace(accountId, JSON.stringify(document));
          }
          if (
            generation === hydrationGeneration &&
            get().accountId === accountId
          ) {
            set({ document, hydration: "ready", errorCode: null });
          }
        } catch {
          if (
            generation === hydrationGeneration &&
            get().accountId === accountId
          ) {
            set({
              document: createDefaultUiLayout(accountId),
              hydration: "error",
              errorCode: "ui_layout_read_failed",
            });
          }
        }
      },
      async reconcile(eligibleRefs) {
        await commit((document) =>
          reconcileLayoutEligibility(document, eligibleRefs),
        );
      },
      pin: (ref) => commit((document) => pinDockEntity(document, ref)),
      unpin: (ref) => commit((document) => unpinDockEntity(document, ref)),
      move: (ref, direction) =>
        commit((document) => moveDockEntity(document, ref, direction)),
      reorder: (source, target) =>
        commit((document) => reorderDockEntity(document, source, target)),
      createFolder: (folderId, label) =>
        commit((document) => createDockFolder(document, folderId, label)),
      renameFolder: (folderId, label) =>
        commit((document) => renameDockFolder(document, folderId, label)),
      moveToFolder: (ref, folderId) =>
        commit((document) => moveDockEntityToFolder(document, ref, folderId)),
      removeFromFolder: (ref) =>
        commit((document) => removeDockEntityFromFolder(document, ref)),
      createCanvas: (canvasId, name) =>
        commit((document) => createMessagesCanvas(document, canvasId, name)),
      renameCanvas: (canvasId, name) =>
        commit((document) => renameMessagesCanvas(document, canvasId, name)),
      moveCanvas: (canvasId, direction) =>
        commit((document) => moveMessagesCanvas(document, canvasId, direction)),
      deleteCanvas: (canvasId) =>
        commit((document) => deleteMessagesCanvas(document, canvasId)),
      commitCanvas: (canvasId, canvas) =>
        commit((document) => commitMessagesCanvas(document, canvasId, canvas)),
      setMessagesDestination: (destination) =>
        commit((document) =>
          selectMessagesDestination(document, destination),
        ),
      rememberClassicAccount: (accountId) =>
        commit((document) => rememberClassicAccount(document, accountId)),
      commitAppearance: (target, appearance) =>
        commit((document) =>
          commitMessagesAppearance(document, target, appearance),
        ),
      async retryWrite() {
        const failed = failedWrite;
        if (failed === null) return;
        const operation = writeQueue.then(async () => {
          const current = get();
          if (
            failedWrite !== failed ||
            current.accountId !== failed.accountId ||
            current.document !== failed.baseDocument ||
            current.hydration !== "ready"
          ) {
            return;
          }
          try {
            await storage.replace(
              failed.accountId,
              JSON.stringify(failed.nextDocument),
            );
            if (
              failedWrite === failed &&
              get().accountId === failed.accountId &&
              get().document === failed.baseDocument
            ) {
              failedWrite = null;
              set({ document: failed.nextDocument, errorCode: null });
            }
          } catch {
            if (get().accountId === failed.accountId) {
              set({ errorCode: "ui_layout_write_failed" });
            }
          }
        });
        writeQueue = operation.catch(() => undefined);
        await operation;
      },
      async reset() {
        const accountId = get().accountId;
        if (accountId === null) return;
        const document = createDefaultUiLayout(accountId);
        try {
          await storage.remove(accountId);
          await storage.replace(accountId, JSON.stringify(document));
          if (get().accountId === accountId) {
            failedWrite = null;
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
    };
  });
}

export const uiLayoutStore = createUiLayoutStore(
  createBrowserUiLayoutStorage(),
);

export function useUiLayoutStore<Selected>(
  selector: (state: UiLayoutState) => Selected,
): Selected {
  return useStore(uiLayoutStore, selector);
}
