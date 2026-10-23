import { describe, expect, it } from "vitest";

import type {
  AppInvalidatedEvent,
  InvalidationScope,
} from "../../bridge/stateEvents";
import {
  createInvalidationCoordinator,
  type ScopedInvalidationTargets,
} from "./invalidationCoordinator";
import type { SnapshotCoordinator } from "./snapshotCoordinator";

function event(
  revision: number,
  scopes: InvalidationScope[],
  overrides: Partial<AppInvalidatedEvent> = {},
): AppInvalidatedEvent {
  return {
    revision,
    accountId: "account-a",
    sessionId: 7,
    full: false,
    fullCause: null,
    scopes,
    ...overrides,
  };
}

function harness() {
  const order: string[] = [];
  const snapshotInvalidations: number[] = [];
  const calls: string[] = [];
  const scheduled: Array<() => void> = [];
  let listener: ((event: AppInvalidatedEvent) => void) | null = null;
  let accountId: string | null = "account-a";
  let unlistenCount = 0;
  const snapshot: SnapshotCoordinator = {
    async start() {
      order.push("snapshot");
    },
    async retryStartup() {
      order.push("snapshot-retry");
    },
    async refresh() {},
    invalidate(revision) {
      snapshotInvalidations.push(revision);
    },
    failStartup() {
      order.push("snapshot-failed");
    },
    stop() {
      order.push("snapshot-stop");
    },
  };
  const targets: ScopedInvalidationTargets = {
    photo(owner) {
      calls.push(`photo:${owner}`);
    },
    conversation(account, peer, revision) {
      calls.push(`conversation:${account}:${peer}:${revision}`);
    },
    visibleConversations(account, revision) {
      calls.push(`visible:${account}:${revision}`);
    },
    activity(revision) {
      calls.push(`activity:${revision}`);
    },
    delivery(account, peer, deliveryId, revision) {
      calls.push(`delivery:${account}:${peer}:${deliveryId}:${revision}`);
    },
    visibleDeliveries(account, revision) {
      calls.push(`visible-deliveries:${account}:${revision}`);
    },
    full(account, revision) {
      calls.push(`full:${account ?? "none"}:${revision}`);
    },
  };
  const coordinator = createInvalidationCoordinator({
    snapshot,
    targets,
    activeAccountId: () => accountId,
    schedule: (flush) => scheduled.push(flush),
    async listen(onInvalidated) {
      order.push("listen");
      listener = onInvalidated;
      return () => {
        listener = null;
        unlistenCount += 1;
      };
    },
  });
  return {
    coordinator,
    order,
    calls,
    snapshotInvalidations,
    emit(next: AppInvalidatedEvent) {
      listener?.(next);
    },
    flush() {
      scheduled.shift()?.();
    },
    setAccount(next: string | null) {
      accountId = next;
    },
    unlistenCount: () => unlistenCount,
  };
}

describe("invalidation coordinator", () => {
  it("refreshes only the named photo, coalesces duplicates and ignores a different account session", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(3, [{ kind: "profilePhoto", accountId: "peer-a" }]));
    test.emit(event(4, [{ kind: "profilePhoto", accountId: "peer-a" }]));
    test.emit(event(5, [{ kind: "profilePhoto", accountId: "peer-b" }], { accountId: "other" }));
    test.flush();
    expect(test.calls).toEqual(["photo:peer-a"]);
    expect(test.snapshotInvalidations).toEqual([]);
  });
  it("owns the listener before snapshot startup and cleans it up", async () => {
    const test = harness();
    await test.coordinator.start();
    expect(test.order).toEqual(["listen", "snapshot"]);

    test.coordinator.stop();
    expect(test.unlistenCount()).toBe(1);
    expect(test.order.at(-1)).toBe("snapshot-stop");
  });

  it("coalesces repeated exact scopes at the latest revision", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(3, [{ kind: "conversation", peerAccountId: "peer" }]));
    test.emit(event(5, [{ kind: "conversation", peerAccountId: "peer" }]));
    test.emit(event(4, [{ kind: "activity" }]));
    test.flush();

    expect(test.calls).toEqual([
      "conversation:account-a:peer:5",
      "activity:5",
    ]);
  });

  it("routes the account selector and leaves Space scopes for the scoped Space feature", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(
      event(8, [
        { kind: "account" },
        { kind: "spaceList" },
        { kind: "space", spaceId: "space" },
        { kind: "spaceChannel", spaceId: "space", channelId: "channel" },
        { kind: "spacePresence", spaceId: "space" },
      ]),
    );
    test.flush();

    // spaceList/space/spaceChannel/spacePresence scopes are routed by the scoped Space
    // feature's own invalidation dispatch instead of this coordinator's
    // `routeScope` (see that function's doc comment); only the account
    // scope still does anything here.
    expect(test.snapshotInvalidations).toEqual([8]);
    expect(test.calls).toEqual([]);
  });

  it("routes delivery to visible activity and the exact mounted peer", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(
      event(8, [
        {
          kind: "delivery",
          peerAccountId: "peer",
          deliveryId: "delivery",
        },
      ]),
    );
    test.flush();

    expect(test.calls).toEqual([
      "activity:8",
      "delivery:account-a:peer:delivery:8",
    ]);
  });

  it("turns full into one bounded mounted-query reconciliation", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(9, [{ kind: "activity" }], { full: true }));
    test.flush();

    expect(test.snapshotInvalidations).toEqual([9]);
    expect(test.calls).toEqual([
      "visible:account-a:9",
      "visible-deliveries:account-a:9",
      "full:account-a:9",
    ]);
  });

  it("rejects previous-account and previous-session events", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(2, [{ kind: "activity" }]));
    test.flush();
    test.setAccount("account-b");
    test.emit(event(3, [{ kind: "activity" }]));
    test.emit(
      event(4, [{ kind: "activity" }], {
        accountId: "account-b",
        sessionId: 8,
      }),
    );
    test.emit(
      event(5, [{ kind: "activity" }], {
        accountId: "account-b",
      }),
    );
    test.flush();

    expect(test.calls).toEqual(["activity:2", "activity:5"]);
  });

  it("uses a full mismatched-account event only to reconcile the snapshot", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(
      event(3, [{ kind: "activity" }], {
        accountId: "account-b",
        full: true,
      }),
    );
    test.flush();

    expect(test.snapshotInvalidations).toEqual([3]);
    expect(test.calls).toEqual([]);

    test.setAccount("account-b");
    test.emit(
      event(4, [{ kind: "activity" }], {
        accountId: "account-b",
      }),
    );
    test.flush();
    expect(test.calls).toEqual(["activity:4"]);
  });

  it("lets a full account transition supersede queued old-account scopes", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(2, [{ kind: "activity" }]));
    test.emit(
      event(3, [], {
        accountId: "account-b",
        full: true,
      }),
    );
    test.flush();

    expect(test.snapshotInvalidations).toEqual([3]);
    expect(test.calls).toEqual([]);
  });

  it("accepts session-bound pre-account progress without inventing an account", async () => {
    const test = harness();
    test.setAccount(null);
    await test.coordinator.start();
    test.emit(event(2, [], { accountId: null, full: true }));
    test.flush();

    expect(test.calls).toEqual(["full:none:2"]);
    expect(test.snapshotInvalidations).toEqual([2]);
  });

  it("keeps queued pre-account progress across account activation", async () => {
    const test = harness();
    test.setAccount(null);
    await test.coordinator.start();
    test.emit(event(2, [], { accountId: null, full: true }));
    test.setAccount("account-a");
    test.flush();

    expect(test.calls).toEqual([
      "visible:account-a:2",
      "visible-deliveries:account-a:2",
      "full:account-a:2",
    ]);
    expect(test.snapshotInvalidations).toEqual([2]);
  });

  it("accepts a new process session after stop and restart", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(event(2, [{ kind: "activity" }]));
    test.flush();
    test.coordinator.stop();

    await test.coordinator.start();
    test.emit(event(3, [{ kind: "activity" }], { sessionId: 8 }));
    test.flush();

    expect(test.calls).toEqual(["activity:2", "activity:3"]);
  });
});
