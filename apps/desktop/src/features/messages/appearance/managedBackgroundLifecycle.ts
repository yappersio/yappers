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
  pending?: AppearanceLayer | null;
}

export type ManagedBackgroundCleanupResult =
  | { status: "ready"; deletedAssetIds: string[] }
  | {
      status: "unavailable";
      reason:
        | "layout-not-ready"
        | "storage-failed"
        | "unproven-reference";
    };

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

export type ManagedBackgroundOperationLeaseResult =
  | { status: "leased"; lease: ManagedBackgroundOperationLease }
  | { status: "empty" }
  | { status: "rejected" };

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
  operations: Map<
    number,
    { ownerSessionId: number; assetIds: Set<string> }
  >;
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
    for (const operation of current.operations.values()) {
      for (const assetId of operation.assetIds) protectedIds.add(assetId);
    }
    return protectedIds;
  }

  // New protection may only descend from an exact-account layout owner, the
  // session's existing refs, or an operation/import lease owned by it.
  function hasProvenance(
    session: ManagedBackgroundSession,
    current: AccountLifecycle,
    requested: ReadonlySet<string>,
  ): boolean {
    const layoutProtection =
      dependencies.getManagedAssetProtection(session.accountId);
    if (layoutProtection === null) return false;
    const allowed = new Set(layoutProtection);
    for (const assetId of current.sessions.get(session.sessionId) ?? []) {
      allowed.add(assetId);
    }
    for (const operation of current.operations.values()) {
      if (operation.ownerSessionId !== session.sessionId) continue;
      for (const assetId of operation.assetIds) allowed.add(assetId);
    }
    for (const assetId of requested) {
      if (!allowed.has(assetId)) return false;
    }
    return true;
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
    session: ManagedBackgroundSession,
    assetIds: ReadonlySet<string>,
  ): ManagedBackgroundOperationLease {
    const current = account(session.accountId);
    const operationId = nextOperationId++;
    current.operations.set(operationId, {
      ownerSessionId: session.sessionId,
      assetIds: new Set(assetIds),
    });
    let active = true;
    return {
      accountId: session.accountId,
      operationId,
      async release() {
        if (!active) return scheduleCleanup(session.accountId);
        active = false;
        current.operations.delete(operationId);
        return scheduleCleanup(session.accountId);
      },
    };
  }

  function openSession(
    session: ManagedBackgroundSession,
    protection: ManagedBackgroundSessionProtection,
  ): Promise<ManagedBackgroundCleanupResult> {
    const current = account(session.accountId);
    const requested = collectSessionProtection(protection);
    if (!hasProvenance(session, current, requested)) {
      current.imageImportReady = false;
      return Promise.resolve({
        status: "unavailable",
        reason:
          dependencies.getManagedAssetProtection(session.accountId) === null
            ? "layout-not-ready"
            : "unproven-reference",
      });
    }
    current.sessions.set(session.sessionId, requested);
    return scheduleCleanup(session.accountId);
  }

  function updateSessionProtection(
    session: ManagedBackgroundSession,
    protection: ManagedBackgroundSessionProtection,
  ): boolean {
    const current = account(session.accountId);
    if (!current.sessions.has(session.sessionId)) return false;
    const requested = collectSessionProtection(protection);
    if (!hasProvenance(session, current, requested)) return false;
    current.sessions.set(session.sessionId, requested);
    return true;
  }

  function closeSession(
    session: ManagedBackgroundSession,
  ): Promise<ManagedBackgroundCleanupResult> {
    account(session.accountId).sessions.delete(session.sessionId);
    return scheduleCleanup(session.accountId);
  }

  function acquireOperationFromSession(
    session: ManagedBackgroundSession,
    appearances: readonly AppearanceLayer[],
  ): ManagedBackgroundOperationLeaseResult {
    const current = account(session.accountId);
    if (!current.sessions.has(session.sessionId)) {
      return { status: "rejected" };
    }
    const assetIds = new Set<string>();
    for (const appearance of appearances) {
      for (const assetId of collectAppearanceManagedBackgroundAssetIds(
        appearance,
      )) {
        assetIds.add(assetId);
      }
    }
    if (assetIds.size === 0) return { status: "empty" };
    if (!hasProvenance(session, current, assetIds)) {
      return { status: "rejected" };
    }
    return {
      status: "leased",
      lease: registerOperation(session, assetIds),
    };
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
        const cleanup = await cleanupWithinQueue(session.accountId, current);
        if (cleanup.status !== "ready") {
          return { status: "rejected", error: "storage-failed" };
        }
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
        session,
        new Set([imported.asset.assetId]),
      );
      if (!current.sessions.has(session.sessionId)) {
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
    acquireOperationFromSession,
    importForSession,
    scheduleCleanup,
  };
}

function collectSessionProtection(
  protection: ManagedBackgroundSessionProtection,
): Set<string> {
  const assetIds = new Set<string>();
  for (const appearance of [
    protection.draft,
    protection.undo,
    protection.pending ?? null,
  ]) {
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
