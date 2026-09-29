// The scoped Space shell's own `app-state-changed` subscription owner (ADR
// 0055 plan slice S7b2b). `scopedSpaceInvalidation.ts` (S7b2a) is a pure
// dispatcher and deliberately does not listen for events itself -- its own
// doc says a future UI slice "calls this from its own effect, passing the
// event's scopes and full straight through". This is that slice: one owner
// for the whole shell (`DesktopShell` mounts it, so the cached lists refetch
// on every route -- plan slice T5), activating the query store for the
// current account, subscribing for as long as it is started, and cleaning up
// its unlistener on stop (the frontend rule "Clean up listeners ... and Tauri
// unlisteners").
//
// `createScopedInvalidationOwner` takes its `listen` dependency the same way
// `app/bootstrap/invalidationCoordinator.ts`'s own
// `createInvalidationCoordinator` takes `dependencies.listen`, so the
// start/stop/event-routing logic is testable by injecting a fake listener
// instead of mocking the real Tauri event system.

import { useEffect, useRef } from "react";

import { listenForInvalidations, type AppInvalidatedEvent } from "../../bridge/stateEvents";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";

import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { scopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ScopedInvalidationOwnerDependencies {
  store: ScopedSpaceQueryStore;
  listen(onInvalidated: (event: AppInvalidatedEvent) => void): Promise<() => void>;
}

export interface ScopedInvalidationOwner {
  start(accountId: string): void;
  stop(): void;
}

const productionDependencies: ScopedInvalidationOwnerDependencies = {
  store: scopedSpaceQueryStore,
  listen: listenForInvalidations,
};

export function createScopedInvalidationOwner(
  dependencies: ScopedInvalidationOwnerDependencies = productionDependencies,
): ScopedInvalidationOwner {
  let unlisten: (() => void) | null = null;
  let generation = 0;

  function stop() {
    generation += 1;
    unlisten?.();
    unlisten = null;
  }

  function start(accountId: string) {
    generation += 1;
    const runGeneration = generation;
    unlisten?.();
    unlisten = null;
    dependencies.store.getState().activateAccount(accountId);
    void dependencies
      .listen((event) => {
        if (generation !== runGeneration) return;
        // The store is scoped to one account at a time; an event carrying a
        // different specific account id must never trigger a refetch here
        // (a `null` event account id is a process-wide event, e.g. shutdown,
        // and is always routed through).
        if (event.accountId !== null && event.accountId !== accountId) return;
        if (TRACE_LATENCY) {
          traceLatency("ev.recv", { revision: event.revision, full: event.full, scopes: event.scopes });
        }
        applyScopedInvalidation(dependencies.store, event.scopes, event.full);
      })
      .then((stopListening) => {
        if (generation !== runGeneration) {
          stopListening();
          return;
        }
        unlisten = stopListening;
      });
  }

  return { start, stop };
}

/** Mounts one `createScopedInvalidationOwner` for the lifetime of the calling component, (re)started whenever `accountId` changes and stopped on unmount. */
export function useScopedSpacesInvalidationOwner(accountId: string | null): void {
  const ownerRef = useRef<ScopedInvalidationOwner | null>(null);
  if (ownerRef.current === null) {
    ownerRef.current = createScopedInvalidationOwner();
  }

  useEffect(() => {
    const owner = ownerRef.current;
    if (owner === null || accountId === null) return;
    owner.start(accountId);
    return () => owner.stop();
  }, [accountId]);
}
