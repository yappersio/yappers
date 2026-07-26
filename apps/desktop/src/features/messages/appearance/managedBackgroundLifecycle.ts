import type {
  AppearanceConfig,
  AppearanceOverrides,
} from "../../../state/layout/appearanceSchema";
import { collectAppearanceManagedBackgroundAssetIds } from "../../../state/layout/managedAssetRefs";
import { uiLayoutStore } from "../../../state/layout/uiLayoutStore";
import {
  importManagedBackground,
  indexedDbManagedBackgroundStorage,
  type ManagedBackgroundImportResult,
  type ManagedBackgroundImportError,
  type ManagedBackgroundStorage,
} from "./managedBackgroundAssets";

type AppearanceLayer = AppearanceConfig | AppearanceOverrides;

export interface ManagedBackgroundSession {
  accountId: string;
  sessionId: number;
}

export interface ManagedBackgroundSessionProtection {
  draft: AppearanceLayer | null;
  undo: AppearanceLayer | null;
}

export type ManagedBackgroundCleanupResult =
  | { status: "ready"; deletedAssetIds: string[] }
  | { status: "unavailable"; reason: "layout-not-ready" | "storage-failed" };

export type ManagedBackgroundLifecycleImportResult =
  | {
      status: "imported" | "duplicate";
      asset: Exclude<
        ManagedBackgroundImportResult,
        { status: "rejected" }
      >["asset"];
      lease: ManagedBackgroundOperationLease;
    }
  | { status: "rejected"; error: ManagedBackgroundImportError }
  | { status: "abandoned" };

export interface ManagedBackgroundOperationLease {
  readonly accountId: string;
  readonly operationId: number;
  release(): Promise<ManagedBackgroundCleanupResult>;
}

export interface ManagedBackgroundLifecycleDependencies {
  storage: Pick<ManagedBackgroundStorage, "list" | "delete">;
  rawImport(
    accountId: string,
    file: File,
  ): Promise<ManagedBackgroundImportResult>;
  getManagedAssetProtection(accountId: string): ReadonlySet<string> | null;
}

interface AccountLifecycle {
  queue: Promise<void>;
  imageImportReady: boolean;
  sessions: Map<number, Set<string>>;
  operations: Map<number, Set<string>>;
  pendingCleanup: Set<string>;
}

export function createManagedBackgroundLifecycle(
  dependencies: ManagedBackgroundLifecycleDependencies,
) {
  const accounts = new Map<string, AccountLifecycle>();
  let nextOperationId = 1;

  function account(accountId: string): AccountLifecycle {
    let current = accounts.get(accountId);
    if (current === undefined) {
      current = {
        queue: Promise.resolve(),
        imageImportReady: false,
        sessions: new Map(),
        operations: new Map(),
        pendingCleanup: new Set(),
      };
      accounts.set(accountId, current);
    }
    return current;
  }

  function enqueue<Result>(
    accountId: string,
    task: (current: AccountLifecycle) => Promise<Result>,
  ): Promise<Result> {
    const current = account(accountId);
    const operation = current.queue.then(() => task(current));
    current.queue = operation.then(
      () => undefined,
      () => undefined,
    );
    return operation;
  }

  function protectionAtExecution(
    accountId: string,
    current: AccountLifecycle,
  ): Set<string> | null {
    const layoutProtection =
      dependencies.getManagedAssetProtection(accountId);
    if (layoutProtection === null) return null;
    const protectedIds = new Set(layoutProtection);
    for (const sessionIds of current.sessions.values()) {
      for (const assetId of sessionIds) protectedIds.add(assetId);
    }
    for (const operationIds of current.operations.values()) {
      for (const assetId of operationIds) protectedIds.add(assetId);
    }
    return protectedIds;
  }

  async function cleanupWithinQueue(
    accountId: string,
    current: AccountLifecycle,
  ): Promise<ManagedBackgroundCleanupResult> {
    if (protectionAtExecution(accountId, current) === null) {
      current.imageImportReady = false;
      return { status: "unavailable", reason: "layout-not-ready" };
    }
    const deletedAssetIds: string[] = [];
    try {
      const assets = await dependencies.storage.list(accountId);
      for (const asset of assets) {
        const protectedIds = protectionAtExecution(accountId, current);
        if (protectedIds === null) {
          current.imageImportReady = false;
          return { status: "unavailable", reason: "layout-not-ready" };
        }
        if (!protectedIds.has(asset.assetId)) {
          await dependencies.storage.delete(accountId, asset.assetId);
          deletedAssetIds.push(asset.assetId);
        }
      }
      current.imageImportReady = true;
      current.pendingCleanup.clear();
      return { status: "ready", deletedAssetIds };
    } catch {
      current.imageImportReady = false;
      return { status: "unavailable", reason: "storage-failed" };
    }
  }

  function scheduleCleanup(
    accountId: string,
  ): Promise<ManagedBackgroundCleanupResult> {
    return enqueue(accountId, (current) =>
      cleanupWithinQueue(accountId, current),
    );
  }

  function registerOperation(
    accountId: string,
    assetIds: ReadonlySet<string>,
  ): ManagedBackgroundOperationLease {
    const current = account(accountId);
    const operationId = nextOperationId++;
    current.operations.set(operationId, new Set(assetIds));
    let active = true;
    return {
      accountId,
      operationId,
      async release() {
        if (!active) return scheduleCleanup(accountId);
        active = false;
        for (const assetId of current.operations.get(operationId) ?? []) {
          current.pendingCleanup.add(assetId);
        }
        current.operations.delete(operationId);
        return scheduleCleanup(accountId);
      },
    };
  }

  function openSession(
    session: ManagedBackgroundSession,
    protection: ManagedBackgroundSessionProtection,
  ): Promise<ManagedBackgroundCleanupResult> {
    account(session.accountId).sessions.set(
      session.sessionId,
      collectSessionProtection(protection),
    );
    return scheduleCleanup(session.accountId);
  }

  function updateSessionProtection(
    session: ManagedBackgroundSession,
    protection: ManagedBackgroundSessionProtection,
  ): boolean {
    const current = account(session.accountId);
    if (!current.sessions.has(session.sessionId)) return false;
    current.sessions.set(
      session.sessionId,
      collectSessionProtection(protection),
    );
    return true;
  }

  function closeSession(
    session: ManagedBackgroundSession,
  ): Promise<ManagedBackgroundCleanupResult> {
    account(session.accountId).sessions.delete(session.sessionId);
    return scheduleCleanup(session.accountId);
  }

  function acquireOperation(
    accountId: string,
    appearances: readonly AppearanceLayer[],
  ): ManagedBackgroundOperationLease {
    const assetIds = new Set<string>();
    for (const appearance of appearances) {
      for (const assetId of collectAppearanceManagedBackgroundAssetIds(
        appearance,
      )) {
        assetIds.add(assetId);
      }
    }
    return registerOperation(accountId, assetIds);
  }

  function importForSession(
    session: ManagedBackgroundSession,
    file: File,
  ): Promise<ManagedBackgroundLifecycleImportResult> {
    return enqueue(session.accountId, async (current) => {
      if (!current.sessions.has(session.sessionId)) {
        return { status: "abandoned" };
      }
      if (!current.imageImportReady) {
        return { status: "rejected", error: "storage-failed" };
      }
      let imported: ManagedBackgroundImportResult;
      try {
        imported = await dependencies.rawImport(session.accountId, file);
      } catch {
        current.imageImportReady = false;
        return { status: "rejected", error: "storage-failed" };
      }
      if (imported.status === "rejected") {
        if (imported.error === "storage-failed") {
          current.imageImportReady = false;
        }
        return imported;
      }
      const lease = registerOperation(
        session.accountId,
        new Set([imported.asset.assetId]),
      );
      if (!current.sessions.has(session.sessionId)) {
        current.pendingCleanup.add(imported.asset.assetId);
        current.operations.delete(lease.operationId);
        await cleanupWithinQueue(session.accountId, current);
        return { status: "abandoned" };
      }
      return { ...imported, lease };
    });
  }

  return {
    openSession,
    updateSessionProtection,
    closeSession,
    acquireOperation,
    importForSession,
    scheduleCleanup,
  };
}

function collectSessionProtection(
  protection: ManagedBackgroundSessionProtection,
): Set<string> {
  const assetIds = new Set<string>();
  for (const appearance of [protection.draft, protection.undo]) {
    if (appearance === null) continue;
    for (const assetId of collectAppearanceManagedBackgroundAssetIds(
      appearance,
    )) {
      assetIds.add(assetId);
    }
  }
  return assetIds;
}

export const managedBackgroundLifecycle = createManagedBackgroundLifecycle({
  storage: indexedDbManagedBackgroundStorage,
  rawImport: importManagedBackground,
  getManagedAssetProtection: (accountId) =>
    uiLayoutStore.getState().getManagedAssetProtection(accountId),
});
