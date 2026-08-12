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
    spaceList(account, revision) {
      calls.push(`space-list:${account}:${revision}`);
    },
    space(account, spaceId, revision) {
      calls.push(`space:${account}:${spaceId}:${revision}`);
    },
    spaceChannel(account, spaceId, channelId, revision) {
      calls.push(`channel:${account}:${spaceId}:${channelId}:${revision}`);
    },
    spaceLifecycle(account, spaceId, revision) {
      calls.push(`lifecycle:${account}:${spaceId}:${revision}`);
    },
    spaceJoinRequests(account, spaceId, revision) {
      calls.push(`join-requests:${account}:${spaceId}:${revision}`);
    },
    spaceRuntime(account, spaceId, revision) {
      calls.push(`runtime:${account}:${spaceId}:${revision}`);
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

  it("routes account and every space selector without entity payloads", async () => {
    const test = harness();
    await test.coordinator.start();
    test.emit(
      event(8, [
        { kind: "account" },
        { kind: "spaceList" },
        { kind: "space", spaceId: "space" },
        { kind: "spaceChannel", spaceId: "space", channelId: "channel" },
        { kind: "spaceLifecycle", spaceId: "space" },
        { kind: "spaceJoinRequests", spaceId: "space" },
        { kind: "spaceRuntime", spaceId: "space" },
      ]),
    );
    test.flush();

    expect(test.snapshotInvalidations).toEqual([8]);
    expect(test.calls).toEqual([
      "space-list:account-a:8",
      "space:account-a:space:8",
      "channel:account-a:space:channel:8",
      "lifecycle:account-a:space:8",
      "join-requests:account-a:space:8",
      "runtime:account-a:space:8",
    ]);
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
