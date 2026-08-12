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
import { collectManagedBackgroundAssetIds } from "./managedAssetRefs";
import {
  reconcileLayoutEligibility,
  reconcileSpaceChannelEligibility,
} from "./reconcileLayout";
import { rememberSpaceChannel } from "./spacesMutations";
import {
  createDefaultUiLayout,
  type UiLayoutDocument,
} from "./schema";
import {
  createBrowserUiLayoutStorage,
  type UiLayoutStorage,
} from "./storageAdapter";

export type LayoutHydrationState = "idle" | "loading" | "ready" | "error";

export type UiLayoutError = {
  code: "ui_layout_write_failed";
};

export type UiLayoutRetryToken = `ui-layout-retry-${number}`;

export type UiLayoutCommitResult =
  | { status: "committed"; retryToken?: UiLayoutRetryToken }
  | { status: "noop"; reason: "already_applied" }
  | { status: "unavailable"; reason: "not_ready" | "superseded" }
  | {
      status: "failed";
      error: UiLayoutError;
      retryToken?: UiLayoutRetryToken;
    };

export interface UiLayoutState {
  accountId: string | null;
  document: UiLayoutDocument | null;
  hydration: LayoutHydrationState;
  errorCode: string | null;
  getManagedAssetProtection(accountId: string): ReadonlySet<string> | null;
  hydrate(accountId: string): Promise<void>;
  reconcile(
    eligibleRefs: readonly PersistedEntityRef[],
    authoritativeSpaceIds?: readonly string[],
  ): Promise<UiLayoutCommitResult>;
  reconcileSpaceChannels(
    spaceId: string,
    eligibleChannelIds: readonly string[],
  ): Promise<UiLayoutCommitResult>;
  pin(ref: PersistedEntityRef): Promise<UiLayoutCommitResult>;
  unpin(ref: PersistedEntityRef): Promise<UiLayoutCommitResult>;
  move(
    ref: PersistedEntityRef,
    direction: DockMoveDirection,
  ): Promise<UiLayoutCommitResult>;
  reorder(
    source: PersistedEntityRef,
    target: PersistedEntityRef,
  ): Promise<UiLayoutCommitResult>;
  createFolder(
    folderId: string,
    label: string,
  ): Promise<UiLayoutCommitResult>;
  renameFolder(
    folderId: string,
    label: string,
  ): Promise<UiLayoutCommitResult>;
  moveToFolder(
    ref: PersistedEntityRef,
    folderId: string,
  ): Promise<UiLayoutCommitResult>;
  removeFromFolder(
    ref: PersistedEntityRef,
  ): Promise<UiLayoutCommitResult>;
  createCanvas(
    canvasId: string,
    name: string,
  ): Promise<UiLayoutCommitResult>;
  renameCanvas(
    canvasId: string,
    name: string,
  ): Promise<UiLayoutCommitResult>;
  moveCanvas(
    canvasId: string,
    direction: CanvasMoveDirection,
  ): Promise<UiLayoutCommitResult>;
  deleteCanvas(canvasId: string): Promise<UiLayoutCommitResult>;
  commitCanvas(
    canvasId: string,
    expectedCanvas: CanvasRecord,
    canvas: CanvasRecord,
  ): Promise<UiLayoutCommitResult>;
  setMessagesDestination(
    destination: MessagesDestination,
  ): Promise<UiLayoutCommitResult>;
  rememberClassicAccount(
    accountId: string | null,
  ): Promise<UiLayoutCommitResult>;
  rememberSpaceChannel(
    spaceId: string,
    channelId: string,
  ): Promise<UiLayoutCommitResult>;
  commitAppearance(
    target: MessagesAppearanceTarget,
    appearance: AppearanceConfig | AppearanceOverrides,
  ): Promise<UiLayoutCommitResult>;
  retryWrite(
    expectedRetryToken?: UiLayoutRetryToken,
  ): Promise<UiLayoutCommitResult>;
  reset(): Promise<UiLayoutCommitResult>;
}

export type UiLayoutStore = StoreApi<UiLayoutState>;

export function createUiLayoutStore(storage: UiLayoutStorage): UiLayoutStore {
  let hydrationGeneration = 0;
  let nextRetryId = 1;
  let failedWrite:
    | {
        accountId: string;
        baseDocument: UiLayoutDocument;
        nextDocument: UiLayoutDocument;
        retryToken: UiLayoutRetryToken;
      }
    | null = null;
  return createStore<UiLayoutState>()((set, get) => {
    let writeQueue: Promise<unknown> = Promise.resolve();
    const commit = (
      mutation: (document: UiLayoutDocument) => UiLayoutDocument,
    ): Promise<UiLayoutCommitResult> => {
      const targetAccountId = get().accountId;
      const operation = writeQueue.then(async () => {
        const current = get();
        if (targetAccountId === null) {
          return { status: "unavailable", reason: "not_ready" } as const;
        }
        if (current.accountId !== targetAccountId) {
          return { status: "unavailable", reason: "superseded" } as const;
        }
        if (current.hydration !== "ready" || current.document === null) {
          return { status: "unavailable", reason: "not_ready" } as const;
        }
        if (
          failedWrite?.accountId === targetAccountId &&
          failedWrite.baseDocument === current.document
        ) {
          return {
            status: "failed",
            error: { code: "ui_layout_write_failed" },
          } as const;
        }
        const next = mutation(current.document);
        if (next === current.document) {
          return { status: "noop", reason: "already_applied" } as const;
        }
        try {
          await storage.replace(current.accountId!, JSON.stringify(next));
          if (
            get().accountId === current.accountId &&
            get().document === current.document
          ) {
            failedWrite = null;
            set({ document: next, errorCode: null });
            return { status: "committed" } as const;
          }
          return { status: "unavailable", reason: "superseded" } as const;
        } catch {
          if (get().accountId === current.accountId) {
            const retryToken =
              `ui-layout-retry-${nextRetryId++}` as UiLayoutRetryToken;
            failedWrite = {
              accountId: current.accountId!,
              baseDocument: current.document,
              nextDocument: next,
              retryToken,
            };
            set({ errorCode: "ui_layout_write_failed" });
            return {
              status: "failed",
              error: { code: "ui_layout_write_failed" },
              retryToken,
            } as const;
          }
          return {
            status: "failed",
            error: { code: "ui_layout_write_failed" },
          } as const;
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
      getManagedAssetProtection(accountId) {
        const current = get();
        if (
          current.accountId !== accountId ||
          current.hydration !== "ready" ||
          current.document === null
        ) {
          return null;
        }
        const protectedIds = collectManagedBackgroundAssetIds(current.document);
        if (failedWrite?.accountId === accountId) {
          for (const assetId of collectManagedBackgroundAssetIds(
            failedWrite.nextDocument,
          )) {
            protectedIds.add(assetId);
          }
        }
        return protectedIds;
      },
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
      async reconcile(eligibleRefs, authoritativeSpaceIds) {
        return commit((document) =>
          reconcileLayoutEligibility(
            document,
            eligibleRefs,
            authoritativeSpaceIds,
          ),
        );
      },
      reconcileSpaceChannels: (spaceId, eligibleChannelIds) =>
        commit((document) =>
          reconcileSpaceChannelEligibility(
            document,
            spaceId,
            new Set(eligibleChannelIds),
          ),
        ),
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
      commitCanvas: (canvasId, expectedCanvas, canvas) =>
        commit((document) =>
          commitMessagesCanvas(document, canvasId, expectedCanvas, canvas),
        ),
      setMessagesDestination: (destination) =>
        commit((document) =>
          selectMessagesDestination(document, destination),
        ),
      rememberClassicAccount: (accountId) =>
        commit((document) => rememberClassicAccount(document, accountId)),
      rememberSpaceChannel: (spaceId, channelId) =>
        commit((document) =>
          rememberSpaceChannel(document, spaceId, channelId),
        ),
      commitAppearance: (target, appearance) =>
        commit((document) =>
          commitMessagesAppearance(document, target, appearance),
        ),
      async retryWrite(expectedRetryToken) {
        const failed = failedWrite;
        if (failed === null) {
          return expectedRetryToken === undefined
            ? { status: "noop", reason: "already_applied" }
            : { status: "unavailable", reason: "superseded" };
        }
        if (
          expectedRetryToken !== undefined &&
          failed.retryToken !== expectedRetryToken
        ) {
          return { status: "unavailable", reason: "superseded" };
        }
        const operation = writeQueue.then(async () => {
          const current = get();
          if (current.accountId !== failed.accountId) {
            return { status: "unavailable", reason: "superseded" } as const;
          }
          if (
            current.hydration !== "ready" ||
            current.document !== failed.baseDocument
          ) {
            return { status: "unavailable", reason: "not_ready" } as const;
          }
          if (
            failedWrite !== failed ||
            (expectedRetryToken !== undefined &&
              failed.retryToken !== expectedRetryToken)
          ) {
            return { status: "unavailable", reason: "superseded" } as const;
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
              return {
                status: "committed",
                retryToken: failed.retryToken,
              } as const;
            }
            return { status: "unavailable", reason: "superseded" } as const;
          } catch {
            if (get().accountId === failed.accountId) {
              set({ errorCode: "ui_layout_write_failed" });
            }
            return {
              status: "failed",
              error: { code: "ui_layout_write_failed" },
              retryToken: failed.retryToken,
            } as const;
          }
        });
        writeQueue = operation.catch(() => undefined);
        return operation;
      },
      reset() {
        const targetAccountId = get().accountId;
        const operation = writeQueue.then(async () => {
          const current = get();
          if (targetAccountId === null) {
            return { status: "unavailable", reason: "not_ready" } as const;
          }
          if (current.accountId !== targetAccountId) {
            return { status: "unavailable", reason: "superseded" } as const;
          }
          if (current.hydration !== "ready" || current.document === null) {
            return { status: "unavailable", reason: "not_ready" } as const;
          }
          const document = createDefaultUiLayout(targetAccountId);
          try {
            await storage.replace(targetAccountId, JSON.stringify(document));
            if (
              get().accountId === targetAccountId &&
              get().document === current.document
            ) {
              failedWrite = null;
              set({
                document,
                hydration: "ready",
                errorCode: null,
              });
              return { status: "committed" } as const;
            }
            return { status: "unavailable", reason: "superseded" } as const;
          } catch {
            if (
              get().accountId === targetAccountId &&
              get().document === current.document
            ) {
              const retryToken =
                `ui-layout-retry-${nextRetryId++}` as UiLayoutRetryToken;
              failedWrite = {
                accountId: targetAccountId,
                baseDocument: current.document,
                nextDocument: document,
                retryToken,
              };
              set({ errorCode: "ui_layout_write_failed" });
              return {
                status: "failed",
                error: { code: "ui_layout_write_failed" },
                retryToken,
              } as const;
            }
            return {
              status: "failed",
              error: { code: "ui_layout_write_failed" },
            } as const;
          }
        });
        writeQueue = operation.catch(() => undefined);
        return operation;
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
