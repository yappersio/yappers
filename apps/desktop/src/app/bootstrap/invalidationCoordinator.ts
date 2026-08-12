import {
  listenForInvalidations,
  type AppInvalidatedEvent,
  type InvalidationScope,
} from "../../bridge/stateEvents";
import { activityQueryAdapter } from "../../features/activity/ActivityQueryAdapter";
import { activityStore } from "../../features/activity/activityStore";
import { conversationQueryAdapter } from "../../features/messages/ConversationQueryAdapter";
import {
  invalidateDeliveryProjection,
  invalidateVisibleDeliveryProjections,
} from "../../features/messages/deliveryProjector";
import { spaceQueryAdapter } from "../../features/spaces/SpaceQueryAdapter";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import type { SnapshotCoordinator } from "./snapshotCoordinator";

type Unlisten = () => void;

export interface ScopedInvalidationTargets {
  conversation(
    accountId: string,
    peerAccountId: string,
    revision: number,
  ): void;
  visibleConversations(accountId: string, revision: number): void;
  activity(revision: number): void;
  delivery(
    accountId: string,
    peerAccountId: string,
    deliveryId: string,
    revision: number,
  ): void;
  visibleDeliveries(accountId: string, revision: number): void;
  spaceList(accountId: string, revision: number): void;
  space(accountId: string, spaceId: string, revision: number): void;
  spaceChannel(
    accountId: string,
    spaceId: string,
    channelId: string,
    revision: number,
  ): void;
  spaceLifecycle(accountId: string, spaceId: string, revision: number): void;
  spaceJoinRequests(accountId: string, spaceId: string, revision: number): void;
  spaceRuntime(accountId: string, spaceId: string, revision: number): void;
  full(accountId: string | null, revision: number): void;
}

export interface InvalidationCoordinatorDependencies {
  snapshot: SnapshotCoordinator;
  listen(
    onInvalidated: (event: AppInvalidatedEvent) => void,
  ): Promise<Unlisten>;
  activeAccountId(): string | null;
  targets: ScopedInvalidationTargets;
  schedule(flush: () => void): void;
}

export function createInvalidationCoordinator(
  dependencies: InvalidationCoordinatorDependencies,
): SnapshotCoordinator {
  let generation = 0;
  let running = false;
  let unlisten: Unlisten | null = null;
  let startupPromise: Promise<void> | null = null;
  let sessionId: number | null = null;
  let scheduled = false;
  let pending: PendingInvalidation | null = null;

  function current(runGeneration: number) {
    return running && generation === runGeneration;
  }

  function eventMatchesActiveAccount(event: AppInvalidatedEvent): boolean {
    const activeAccountId = dependencies.activeAccountId();
    return (
      event.full ||
      event.accountId === null ||
      activeAccountId === null ||
      event.accountId === activeAccountId
    );
  }

  function receive(runGeneration: number, event: AppInvalidatedEvent) {
    if (
      !current(runGeneration) ||
      !Number.isSafeInteger(event.revision) ||
      event.revision < 0 ||
      !Number.isSafeInteger(event.sessionId) ||
      event.sessionId < 0
    ) {
      return;
    }
    if (sessionId !== null && event.sessionId !== sessionId) return;
    if (
      pending?.accountId !== null &&
      pending?.accountId !== undefined &&
      event.accountId !== null &&
      event.accountId !== pending.accountId
    ) {
      if (!event.full) return;
      pending = null;
    }
    if (!eventMatchesActiveAccount(event)) return;
    sessionId ??= event.sessionId;
    pending = mergeInvalidation(pending, event);
    if (scheduled) return;
    scheduled = true;
    dependencies.schedule(() => flush(runGeneration));
  }

  function flush(runGeneration: number) {
    scheduled = false;
    const batch = pending;
    pending = null;
    if (batch === null || !current(runGeneration)) return;
    const activeAccountId = dependencies.activeAccountId();
    if (
      activeAccountId !== null &&
      batch.accountId !== null &&
      batch.accountId !== activeAccountId
    ) {
      if (batch.full) dependencies.snapshot.invalidate(batch.revision);
      return;
    }

    if (batch.full) {
      dependencies.snapshot.invalidate(batch.revision);
      if (activeAccountId !== null) {
        dependencies.targets.visibleConversations(
          activeAccountId,
          batch.revision,
        );
        dependencies.targets.visibleDeliveries(
          activeAccountId,
          batch.revision,
        );
      }
      dependencies.targets.full(activeAccountId, batch.revision);
      return;
    }
    for (const scope of batch.scopes.values()) {
      routeScope(dependencies, activeAccountId, batch.revision, scope);
    }
  }

  async function runStartup() {
    generation += 1;
    const runGeneration = generation;
    running = true;
    try {
      const stopListening = await dependencies.listen((event) => {
        receive(runGeneration, event);
      });
      if (!current(runGeneration)) {
        stopListening();
        return;
      }
      unlisten = stopListening;
    } catch (error) {
      if (current(runGeneration)) {
        dependencies.snapshot.failStartup(error);
      }
      return;
    }
    await dependencies.snapshot.start();
  }

  function start() {
    if (startupPromise !== null) return startupPromise;
    const started = unlisten === null
      ? runStartup()
      : dependencies.snapshot.retryStartup();
    startupPromise = started;
    void started.finally(() => {
      if (startupPromise === started) startupPromise = null;
    });
    return started;
  }

  return {
    start,
    retryStartup: start,
    refresh: () => dependencies.snapshot.refresh(),
    invalidate: (revision) => dependencies.snapshot.invalidate(revision),
    failStartup: (error) => dependencies.snapshot.failStartup(error),
    stop() {
      running = false;
      generation += 1;
      pending = null;
      scheduled = false;
      startupPromise = null;
      unlisten?.();
      unlisten = null;
      sessionId = null;
      dependencies.snapshot.stop();
    },
  };
}

interface PendingInvalidation {
  revision: number;
  accountId: string | null;
  full: boolean;
  scopes: Map<string, InvalidationScope>;
}

function mergeInvalidation(
  pending: PendingInvalidation | null,
  event: AppInvalidatedEvent,
): PendingInvalidation {
  const merged = pending ?? {
    revision: event.revision,
    accountId: event.accountId,
    full: false,
    scopes: new Map<string, InvalidationScope>(),
  };
  merged.revision = Math.max(merged.revision, event.revision);
  merged.accountId = event.accountId ?? merged.accountId;
  merged.full ||= event.full;
  for (const scope of event.scopes) {
    merged.scopes.set(scopeKey(scope), scope);
  }
  return merged;
}

function routeScope(
  dependencies: InvalidationCoordinatorDependencies,
  accountId: string | null,
  revision: number,
  scope: InvalidationScope,
) {
  switch (scope.kind) {
    case "account":
      dependencies.snapshot.invalidate(revision);
      break;
    case "conversation":
      if (accountId !== null) {
        dependencies.targets.conversation(
          accountId,
          scope.peerAccountId,
          revision,
        );
      }
      break;
    case "activity":
      dependencies.targets.activity(revision);
      break;
    case "delivery":
      dependencies.targets.activity(revision);
      if (accountId !== null) {
        dependencies.targets.delivery(
          accountId,
          scope.peerAccountId,
          scope.deliveryId,
          revision,
        );
      }
      break;
    case "spaceList":
      if (accountId !== null) {
        dependencies.targets.spaceList(accountId, revision);
      }
      break;
    case "space":
      if (accountId !== null) {
        dependencies.targets.space(accountId, scope.spaceId, revision);
      }
      break;
    case "spaceChannel":
      if (accountId !== null) {
        dependencies.targets.spaceChannel(
          accountId,
          scope.spaceId,
          scope.channelId,
          revision,
        );
      }
      break;
    case "spaceLifecycle":
      if (accountId !== null) {
        dependencies.targets.spaceLifecycle(
          accountId,
          scope.spaceId,
          revision,
        );
      }
      break;
    case "spaceJoinRequests":
      if (accountId !== null) {
        dependencies.targets.spaceJoinRequests(
          accountId,
          scope.spaceId,
          revision,
        );
      }
      break;
    case "spaceRuntime":
      if (accountId !== null) {
        dependencies.targets.spaceRuntime(accountId, scope.spaceId, revision);
      }
      break;
  }
}

function scopeKey(scope: InvalidationScope): string {
  switch (scope.kind) {
    case "account":
    case "activity":
    case "spaceList":
      return scope.kind;
    case "conversation":
      return `${scope.kind}:${scope.peerAccountId}`;
    case "delivery":
      return `${scope.kind}:${scope.peerAccountId}:${scope.deliveryId}`;
    case "space":
    case "spaceLifecycle":
    case "spaceJoinRequests":
    case "spaceRuntime":
      return `${scope.kind}:${scope.spaceId}`;
    case "spaceChannel":
      return `${scope.kind}:${scope.spaceId}:${scope.channelId}`;
  }
}

function activeAccountId(): string | null {
  const loadState = canonicalStore.getState().loadState;
  if (loadState.kind !== "ready") return null;
  const account = loadState.snapshot.account;
  return account.state === "ready" || account.state === "recovery_required"
    ? account.accountId
    : null;
}

export function createDesktopInvalidationCoordinator(
  snapshot: SnapshotCoordinator,
): SnapshotCoordinator {
  const coordinator = createInvalidationCoordinator({
    snapshot,
    listen: listenForInvalidations,
    activeAccountId,
    schedule: (flush) => queueMicrotask(flush),
    targets: {
      conversation(accountId, peerAccountId, revision) {
        void conversationQueryAdapter.invalidateNewest(
          accountId,
          peerAccountId,
          revision,
        );
      },
      visibleConversations(accountId, revision) {
        void conversationQueryAdapter.invalidateVisible(accountId, revision);
      },
      activity(revision) {
        void activityQueryAdapter.invalidateRecent(revision);
        const cursor = activityStore.getState().page.cursor;
        void activityQueryAdapter.invalidatePage(cursor, revision);
      },
      delivery(accountId, peerAccountId, _deliveryId, revision) {
        invalidateDeliveryProjection(accountId, peerAccountId, revision);
      },
      visibleDeliveries(accountId, revision) {
        invalidateVisibleDeliveryProjections(accountId, revision);
      },
      spaceList(accountId, revision) {
        void spaceQueryAdapter.invalidateList(accountId, revision);
      },
      space(accountId, spaceId, revision) {
        void spaceQueryAdapter.invalidateSpace(accountId, spaceId, revision);
      },
      spaceChannel(accountId, spaceId, channelId, revision) {
        void spaceQueryAdapter.invalidateChannel(
          accountId,
          spaceId,
          channelId,
          revision,
        );
      },
      spaceLifecycle(accountId, spaceId, revision) {
        void spaceQueryAdapter.invalidateLifecycle(
          accountId,
          spaceId,
          revision,
        );
      },
      spaceJoinRequests(accountId, spaceId, revision) {
        void spaceQueryAdapter.invalidateJoinRequests(
          accountId,
          spaceId,
          revision,
        );
      },
      spaceRuntime(accountId, spaceId, revision) {
        void spaceQueryAdapter.invalidateRuntime(
          accountId,
          spaceId,
          revision,
        );
      },
      full(accountId, revision) {
        void activityQueryAdapter.invalidateRecent(revision);
        const cursor = activityStore.getState().page.cursor;
        void activityQueryAdapter.invalidatePage(cursor, revision);
        if (accountId === null) {
          spaceQueryAdapter.reset();
        } else {
          void spaceQueryAdapter.invalidateVisible(accountId, revision);
        }
      },
    },
  });
  let unsubscribeAccount: (() => void) | null = null;
  let observedAccountId: string | null | undefined;

  function reconcileSpaceAccount() {
    const accountId = activeAccountId();
    if (accountId === observedAccountId) return;
    observedAccountId = accountId;
    if (accountId === null) {
      spaceQueryAdapter.reset();
    } else {
      spaceQueryAdapter.activateAccount(accountId);
    }
  }

  function start() {
    if (unsubscribeAccount === null) {
      reconcileSpaceAccount();
      unsubscribeAccount = canonicalStore.subscribe(reconcileSpaceAccount);
    }
    return coordinator.start();
  }

  return {
    start,
    retryStartup: start,
    refresh: () => coordinator.refresh(),
    invalidate: (revision) => coordinator.invalidate(revision),
    failStartup: (error) => coordinator.failStartup(error),
    stop() {
      unsubscribeAccount?.();
      unsubscribeAccount = null;
      observedAccountId = undefined;
      spaceQueryAdapter.reset();
      coordinator.stop();
    },
  };
}
