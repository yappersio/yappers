import { beforeEach, describe, expect, it, vi } from "vitest";

import type { AppInvalidatedEvent } from "../../bridge/stateEvents";

import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { createScopedInvalidationOwner } from "./useScopedSpacesInvalidationOwner";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("./scopedSpaceInvalidation", () => ({
  applyScopedInvalidation: vi.fn(),
}));

function event(overrides: Partial<AppInvalidatedEvent> = {}): AppInvalidatedEvent {
  return {
    revision: 1,
    accountId: "account-a",
    sessionId: 1,
    full: false,
    fullCause: null,
    scopes: [{ kind: "spaceList" }],
    ...overrides,
  };
}

function harness() {
  const store = createScopedSpaceQueryStore();
  let deliver: ((event: AppInvalidatedEvent) => void) | null = null;
  const unlisten = vi.fn();
  const listen = vi.fn((onInvalidated: (event: AppInvalidatedEvent) => void) => {
    deliver = onInvalidated;
    return Promise.resolve(unlisten);
  });
  const owner = createScopedInvalidationOwner({ store, listen });
  return {
    store,
    owner,
    listen,
    unlisten,
    deliver: (e: AppInvalidatedEvent) => deliver?.(e),
  };
}

beforeEach(() => {
  vi.mocked(applyScopedInvalidation).mockReset();
});

describe("createScopedInvalidationOwner", () => {
  it("activates the query store for the started account", () => {
    const { store, owner } = harness();
    owner.start("account-a");
    expect(store.getState().accountId).toBe("account-a");
  });

  it("routes a matching event's scopes and full flag into applyScopedInvalidation", async () => {
    const { store, owner, deliver } = harness();
    owner.start("account-a");
    await Promise.resolve();

    deliver(event({ scopes: [{ kind: "space", spaceId: "s1" }], full: false }));

    expect(applyScopedInvalidation).toHaveBeenCalledWith(
      store,
      [{ kind: "space", spaceId: "s1" }],
      false,
    );
  });

  it("routes a full event through with full: true", async () => {
    const { store, owner, deliver } = harness();
    owner.start("account-a");
    await Promise.resolve();

    deliver(event({ full: true, scopes: [] }));

    expect(applyScopedInvalidation).toHaveBeenCalledWith(store, [], true);
  });

  it("ignores an event carrying a different specific account id", async () => {
    const { owner, deliver } = harness();
    owner.start("account-a");
    await Promise.resolve();

    deliver(event({ accountId: "account-b" }));

    expect(applyScopedInvalidation).not.toHaveBeenCalled();
  });

  it("still routes a process-wide event (null account id)", async () => {
    const { owner, deliver } = harness();
    owner.start("account-a");
    await Promise.resolve();

    deliver(event({ accountId: null, full: true, scopes: [] }));

    expect(applyScopedInvalidation).toHaveBeenCalledTimes(1);
  });

  it("unsubscribes on stop and ignores further events", async () => {
    const { owner, deliver, unlisten } = harness();
    owner.start("account-a");
    await Promise.resolve();

    owner.stop();
    expect(unlisten).toHaveBeenCalledTimes(1);

    deliver(event());
    expect(applyScopedInvalidation).not.toHaveBeenCalled();
  });

  it("discards a stale listener that resolves after a newer start has begun", async () => {
    const store = createScopedSpaceQueryStore();
    let resolveFirstListen!: (unlisten: () => void) => void;
    const firstUnlisten = vi.fn();
    const secondUnlisten = vi.fn();
    const listen = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<() => void>((resolve) => {
            resolveFirstListen = resolve;
          }),
      )
      .mockImplementationOnce(() => Promise.resolve(secondUnlisten));
    const owner = createScopedInvalidationOwner({ store, listen });

    owner.start("account-a");
    owner.start("account-b");
    resolveFirstListen(firstUnlisten);
    await Promise.resolve();
    await Promise.resolve();

    // The stale first subscription was torn down immediately once it
    // resolved late; the second (current) one was kept.
    expect(firstUnlisten).toHaveBeenCalledTimes(1);
    expect(secondUnlisten).not.toHaveBeenCalled();

    owner.stop();
    expect(secondUnlisten).toHaveBeenCalledTimes(1);
  });
});
