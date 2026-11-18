import {
  commandErrorCode,
  getAppSnapshot,
  type AppSnapshot,
} from "../../bridge/backend";
import {
  canonicalStore,
  type CanonicalStore,
} from "../../state/canonical/canonicalStore";
import { noticeAccountSwitching, whenAccountsBound } from "./accountBoot";
import { endSwitching } from "../../features/accounts/switchingStore";

export interface SnapshotCoordinatorDependencies {
  store: CanonicalStore;
  getSnapshot(): Promise<AppSnapshot>;
  errorCode(error: unknown): string;
  /** The page's account bind (and its slot sweep); the first snapshot waits for it. */
  ready?(): Promise<void>;
  /** The first snapshot has arrived (or failed): the boot switch notice is done. */
  settled?(): void;
}

export interface SnapshotCoordinator {
  start(): Promise<void>;
  retryStartup(): Promise<void>;
  refresh(): Promise<void>;
  invalidate(revision: number): void;
  failStartup(error: unknown): void;
  stop(): void;
}

export function createSnapshotCoordinator(
  dependencies: SnapshotCoordinatorDependencies,
): SnapshotCoordinator {
  let generation = 0;
  let running = false;
  let refreshPromise: Promise<void> | null = null;
  let startupPromise: Promise<void> | null = null;
  let requiredRevision = -1;

  function current(runGeneration: number): boolean {
    return running && generation === runGeneration;
  }

  async function fetchSnapshot(
    runGeneration: number,
    kind: "startup" | "refresh",
    startingRevision = dependencies.store.getState().revision,
  ): Promise<AppSnapshot | null> {
    if (kind === "startup") {
      await dependencies.ready?.();
      dependencies.store.getState().beginStartup();
    } else {
      dependencies.store.getState().beginRefresh();
    }

    try {
      const snapshot = await dependencies.getSnapshot();
      if (!current(runGeneration)) {
        return null;
      }
      dependencies.store.getState().acceptSnapshot(snapshot);
      return snapshot;
    } catch (error) {
      if (!current(runGeneration)) {
        return null;
      }
      const code = dependencies.errorCode(error);
      noticeAccountSwitching(code);
      if (kind === "startup") {
        if (startingRevision >= 0) {
          dependencies.store.getState().failRefresh(code);
        } else {
          dependencies.store.getState().failStartup(code);
        }
      } else {
        dependencies.store.getState().failRefresh(code);
      }
      throw error;
    } finally {
      if (kind === "startup") dependencies.settled?.();
    }
  }

  async function drainInvalidations(runGeneration: number) {
    try {
      while (
        current(runGeneration) &&
        requiredRevision > dependencies.store.getState().revision
      ) {
        const revisionBeforeFetch = dependencies.store.getState().revision;
        const snapshot = await fetchSnapshot(runGeneration, "refresh");
        if (
          snapshot === null ||
          snapshot.revision <= revisionBeforeFetch
        ) {
          break;
        }
      }
    } catch {
      // Refresh failure is retained in canonical state. A later invalidation or
      // explicit refresh can reconcile it.
    } finally {
      if (current(runGeneration)) {
        refreshPromise = null;
        if (requiredRevision <= dependencies.store.getState().revision) {
          requiredRevision = dependencies.store.getState().revision;
        }
      }
    }
  }

  function invalidate(runGeneration: number, revision: number) {
    if (
      !current(runGeneration) ||
      revision <= dependencies.store.getState().revision
    ) {
      return;
    }
    requiredRevision = Math.max(requiredRevision, revision);
    refreshPromise ??= drainInvalidations(runGeneration);
  }

  async function runStartup() {
    generation += 1;
    const runGeneration = generation;
    const startingRevision = dependencies.store.getState().revision;
    running = true;
    refreshPromise = null;
    requiredRevision = dependencies.store.getState().revision;
    try {
      await fetchSnapshot(runGeneration, "startup", startingRevision);
    } catch {
      // Startup error and exact code are retained for retry.
    }
  }

  function start(): Promise<void> {
    if (startupPromise !== null) return startupPromise;
    const pending = runStartup();
    startupPromise = pending;
    void pending.then(
      () => {
        if (startupPromise === pending) startupPromise = null;
      },
      () => {
        if (startupPromise === pending) startupPromise = null;
      },
    );
    return pending;
  }

  return {
    start,
    retryStartup: start,
    async refresh() {
      const runGeneration = generation;
      if (!current(runGeneration)) {
        return;
      }
      await fetchSnapshot(runGeneration, "refresh");
    },
    invalidate(revision) {
      invalidate(generation, revision);
    },
    failStartup(error) {
      const code = dependencies.errorCode(error);
      if (dependencies.store.getState().revision >= 0) {
        dependencies.store.getState().failRefresh(code);
      } else {
        dependencies.store.getState().failStartup(code);
      }
    },
    stop() {
      running = false;
      generation += 1;
      refreshPromise = null;
      startupPromise = null;
    },
  };
}

export function createDesktopSnapshotCoordinator(): SnapshotCoordinator {
  return createSnapshotCoordinator({
    store: canonicalStore,
    getSnapshot: getAppSnapshot,
    errorCode: commandErrorCode,
    ready: whenAccountsBound,
    settled: endSwitching,
  });
}
