import {
  commandErrorCode,
  getAppSnapshot,
  type AppSnapshot,
} from "../../bridge/backend";
import { listenForStateChanges } from "../../bridge/stateEvents";
import {
  canonicalStore,
  type CanonicalStore,
} from "../../state/canonical/canonicalStore";

type Unlisten = () => void;

export interface SnapshotCoordinatorDependencies {
  store: CanonicalStore;
  getSnapshot(): Promise<AppSnapshot>;
  listen(onRevision: (revision: number) => void): Promise<Unlisten>;
  errorCode(error: unknown): string;
}

export interface SnapshotCoordinator {
  start(): Promise<void>;
  retryStartup(): Promise<void>;
  refresh(): Promise<void>;
  stop(): void;
}

export function createSnapshotCoordinator(
  dependencies: SnapshotCoordinatorDependencies,
): SnapshotCoordinator {
  let generation = 0;
  let running = false;
  let unlisten: Unlisten | null = null;
  let refreshPromise: Promise<void> | null = null;
  let startupPromise: Promise<void> | null = null;
  let requiredRevision = -1;

  function current(runGeneration: number): boolean {
    return running && generation === runGeneration;
  }

  function detachListener() {
    unlisten?.();
    unlisten = null;
  }

  async function fetchSnapshot(
    runGeneration: number,
    kind: "startup" | "refresh",
    startingRevision = dependencies.store.getState().revision,
  ): Promise<AppSnapshot | null> {
    if (kind === "startup") {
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
    detachListener();

    try {
      const stopListening = await dependencies.listen((revision) => {
        invalidate(runGeneration, revision);
      });
      if (!current(runGeneration)) {
        stopListening();
        return;
      }
      unlisten = stopListening;
    } catch (error) {
      if (current(runGeneration)) {
        const code = dependencies.errorCode(error);
        if (startingRevision >= 0) {
          dependencies.store.getState().failRefresh(code);
        } else {
          dependencies.store.getState().failStartup(code);
        }
      }
      return;
    }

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
    stop() {
      running = false;
      generation += 1;
      refreshPromise = null;
      startupPromise = null;
      detachListener();
    },
  };
}

export function createDesktopSnapshotCoordinator(): SnapshotCoordinator {
  return createSnapshotCoordinator({
    store: canonicalStore,
    getSnapshot: getAppSnapshot,
    listen: listenForStateChanges,
    errorCode: commandErrorCode,
  });
}
