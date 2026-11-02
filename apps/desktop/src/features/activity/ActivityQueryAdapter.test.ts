import { describe, expect, it, vi } from "vitest";

import type {
  ActivityCursorSnapshot,
  ActivityItemSnapshot,
  ActivityPageResponse,
  RecentActivityResponse,
} from "../../bridge/backend";
import { createActivityQueryAdapter } from "./ActivityQueryAdapter";
import { createActivityStore } from "./activityStore";

describe("ActivityQueryAdapter", () => {
  it("queries recent activity only while visible and on newer revision", async () => {
    const store = createActivityStore();
    const recent = vi.fn(async () => recentResponse(7, 60));
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent, page: vi.fn() },
    });

    expect(await adapter.invalidateRecent(7)).toBe(false);
    expect(recent).not.toHaveBeenCalled();
    await adapter.openRecent(7);
    expect(recent).toHaveBeenCalledTimes(1);
    expect(store.getState().recent.items).toHaveLength(50);
    await adapter.invalidateRecent(7);
    expect(recent).toHaveBeenCalledTimes(1);
    await adapter.invalidateRecent(8);
    expect(recent).toHaveBeenCalledTimes(2);
    adapter.closeRecent();
    await adapter.invalidateRecent(9);
    expect(recent).toHaveBeenCalledTimes(2);
  });

  it("preserves safe recent rows when a revision refresh fails", async () => {
    const store = createActivityStore();
    const recent = vi
      .fn<() => Promise<RecentActivityResponse>>()
      .mockResolvedValueOnce(recentResponse(4, 2))
      .mockRejectedValueOnce({ code: "store_unavailable" });
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent, page: vi.fn() },
    });
    await adapter.openRecent(4);
    const safeRows = store.getState().recent.items;
    await adapter.invalidateRecent(5);
    expect(store.getState().recent.items).toBe(safeRows);
    expect(store.getState().recent.status).toBe("degraded");
    expect(store.getState().recent.errorCode).toBe("store_unavailable");
  });

  it("refreshes retained hidden queries when they reopen after an event", async () => {
    const store = createActivityStore();
    const recent = vi
      .fn<() => Promise<RecentActivityResponse>>()
      .mockResolvedValueOnce(recentResponse(4, 1, "old"))
      .mockResolvedValueOnce(recentResponse(9, 1, "new"));
    const page = vi
      .fn<
        (
          cursor: ActivityCursorSnapshot | null,
        ) => Promise<ActivityPageResponse>
      >()
      .mockResolvedValueOnce(pageResponse(4, "old"))
      .mockResolvedValueOnce(pageResponse(9, "new"));
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent, page },
    });
    const cursor = { createdAtMs: 4, deliveryId: "cursor" };

    await adapter.openRecent(4);
    await adapter.openPage(cursor, 4);
    adapter.closeRecent();
    adapter.closePage();
    expect(await adapter.invalidateRecent(9)).toBe(false);
    expect(await adapter.invalidatePage(cursor, 9)).toBe(false);
    expect(recent).toHaveBeenCalledOnce();
    expect(page).toHaveBeenCalledOnce();

    await adapter.openRecent(4);
    await adapter.openPage(cursor, 4);
    expect(recent).toHaveBeenCalledTimes(2);
    expect(page).toHaveBeenCalledTimes(2);
    expect(store.getState().recent.items?.[0]?.deliveryId).toBe("new-0");
    expect(store.getState().page.items?.[0]?.deliveryId).toBe("new-0");
  });

  it("projects only approved activity metadata into memory state", async () => {
    const store = createActivityStore();
    const unsafeItem = {
      ...activityItem("unsafe"),
      payload: "private plaintext",
      ciphertext: "private ciphertext",
      issue: { reason: "confirmation_pending" as const, source: "local_state" as const,
        retryAvailable: true, cancelAvailable: true, needsUserAction: false, recovery: "wait" as const,
        secret: "not approved issue content" },
      localDelivery: {
        attemptCount: 2,
        lastAttemptAtMs: 3,
        nextRetryAtMs: 4,
        terminalAtMs: null,
        progress: null, mailboxStored: true,
        secret: "not approved",
      },
    };
    const recent = vi.fn(async () => ({
      revision: 1,
      items: [unsafeItem],
      providerItems: [
        {
          sequence: 1,
          occurredAtMs: 2,
          direction: "inbound" as const,
          outcome: "accepted" as const,
          byteCount: 3,
          contentIdPrefix: "content",
          ciphertextHashPrefix: "hash",
          endpointIdPrefix: "endpoint",
          authorizedPeerAccountId: "peer",
          payload: "provider plaintext",
          ciphertext: "provider ciphertext",
        },
      ],
    }));
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent, page: vi.fn() },
    });

    await adapter.openRecent(1);

    const serialized = JSON.stringify(store.getState().recent);
    expect(serialized).not.toContain("private plaintext");
    expect(serialized).not.toContain("private ciphertext");
    expect(serialized).not.toContain("not approved");
    expect(store.getState().recent.items?.[0]?.localDelivery?.mailboxStored).toBe(true);
    expect(store.getState().recent.items?.[0]?.issue).toEqual({ reason: "confirmation_pending", source: "local_state",
      retryAvailable: true, cancelAvailable: true, needsUserAction: false, recovery: "wait" });
    expect(store.getState().recent.providerItems?.[0]?.ciphertextHashPrefix).toBe(
      "hash",
    );
  });

  it("drops a stale recent response after close or newer request", async () => {
    const store = createActivityStore();
    const first = deferred<RecentActivityResponse>();
    const second = deferred<RecentActivityResponse>();
    const recent = vi
      .fn<() => Promise<RecentActivityResponse>>()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent, page: vi.fn() },
    });
    const pendingFirst = adapter.openRecent(1);
    const pendingSecond = adapter.retryRecent(2);
    second.resolve(recentResponse(2, 1, "new"));
    await pendingSecond;
    first.resolve(recentResponse(1, 1, "old"));
    await pendingFirst;
    expect(store.getState().recent.items?.[0]?.deliveryId).toBe("new-0");

    const third = deferred<RecentActivityResponse>();
    recent.mockReturnValueOnce(third.promise);
    const pendingThird = adapter.retryRecent(3);
    adapter.closeRecent();
    third.resolve(recentResponse(3, 1, "closed"));
    await pendingThird;
    expect(store.getState().recent.items?.[0]?.deliveryId).toBe("new-0");
  });

  it("passes cursor unchanged and rejects a stale page response", async () => {
    const store = createActivityStore();
    const first = deferred<ActivityPageResponse>();
    const second = deferred<ActivityPageResponse>();
    const page = vi
      .fn<(cursor: ActivityCursorSnapshot | null) => Promise<ActivityPageResponse>>()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const adapter = createActivityQueryAdapter({
      store,
      queries: { recent: vi.fn(), page },
    });
    const cursorOne = { createdAtMs: 10, deliveryId: "one" };
    const cursorTwo = { createdAtMs: 9, deliveryId: "two" };
    const pendingOne = adapter.openPage(cursorOne, 1);
    const pendingTwo = adapter.invalidatePage(cursorTwo, 2);
    expect(page.mock.calls[0]?.[0]).toBe(cursorOne);
    expect(page.mock.calls[1]?.[0]).toBe(cursorTwo);
    second.resolve(pageResponse(2, "new"));
    await pendingTwo;
    first.resolve(pageResponse(1, "old"));
    await pendingOne;
    expect(store.getState().page.items?.[0]?.deliveryId).toBe("new-0");
    expect(store.getState().page.cursor).toBe(cursorTwo);
  });
});

function recentResponse(
  revision: number,
  count: number,
  prefix = "delivery",
): RecentActivityResponse {
  return {
    revision,
    items: Array.from({ length: count }, (_, index) =>
      activityItem(`${prefix}-${index}`),
    ),
    providerItems: [],
  };
}

function pageResponse(
  revision: number,
  prefix: string,
): ActivityPageResponse {
  return {
    revision,
    items: [activityItem(`${prefix}-0`)],
    nextCursor: null,
  };
}

function activityItem(deliveryId: string): ActivityItemSnapshot {
  return {
    deliveryId,
    packetId: `packet-${deliveryId}`,
    localDeviceId: "device",
    localDeviceGeneration: 1,
    direction: "outgoing",
    peerAccountId: "peer",
    deliveryRevision: 1,
    packetKind: "generic",
    contentType: "text/plain; charset=utf-8",
    byteCount: 1,
    createdAtMs: 1,
    state: "pending",
    localDelivery: null,
    issue: { reason: "none", source: "unknown", retryAvailable: false, cancelAvailable: false,
      needsUserAction: false, recovery: "none" },
  };
}

function deferred<Value>() {
  let resolve: (value: Value) => void = () => undefined;
  const promise = new Promise<Value>((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}
