import { describe, expect, it } from "vitest";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { createDeadhandStore } from "./deadhandStore";

function status(seq: number, overrides: Partial<DeadhandStatus> = {}): DeadhandStatus {
  return {
    available: true,
    panicShortcut: null,
    duressSet: false,
    inactivityDays: null,
    lastUnlockedAtMs: null,
    wipeDueAtMs: null,
    recoveryWordsAvailable: true,
    seq,
    ...overrides,
  };
}

describe("the deadhand store", () => {
  it("starts knowing nothing, and takes the first status", () => {
    const store = createDeadhandStore();
    expect(store.getState().status).toBeNull();
    expect(store.getState().shortcut).toBe("off");
    store.getState().apply(status(3));
    expect(store.getState().status?.seq).toBe(3);
  });

  it("keeps the newer of two statuses: a late read never undoes an event", () => {
    const store = createDeadhandStore();
    store.getState().apply(status(5, { duressSet: true }));
    store.getState().apply(status(4, { duressSet: false }));
    expect(store.getState().status).toMatchObject({ seq: 5, duressSet: true });
    store.getState().apply(status(5, { duressSet: true }));
    store.getState().apply(status(6, { duressSet: false }));
    expect(store.getState().status).toMatchObject({ seq: 6, duressSet: false });
  });

  it("calls the status unreadable only while none is held, and a status ends that", () => {
    const store = createDeadhandStore();
    store.getState().markUnreadable();
    expect(store.getState().unreadable).toBe(true);
    store.getState().markReading();
    expect(store.getState().unreadable).toBe(false);
    store.getState().markUnreadable();
    store.getState().apply(status(1));
    expect(store.getState().unreadable).toBe(false);
    // A failed read after one succeeded leaves the known status alone.
    store.getState().markUnreadable();
    expect(store.getState().unreadable).toBe(false);
    expect(store.getState().status).not.toBeNull();
  });

  it("keeps where the panic shortcut stands with the system", () => {
    const store = createDeadhandStore();
    store.getState().setShortcut("unavailable");
    expect(store.getState().shortcut).toBe("unavailable");
  });
});
