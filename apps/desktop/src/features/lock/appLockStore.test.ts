import { describe, expect, it } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { appLockCovers, appLockPhaseOf, createAppLockStore } from "./appLockStore";

function status(overrides: Partial<AppLockStatus> = {}): AppLockStatus {
  return {
    passwordSet: true,
    locked: false,
    keysSealed: false,
    retryAtMs: null,
    seq: 0,
    ...overrides,
  };
}

describe("the app lock store", () => {
  it("shows nothing of the app until the first status arrives (a start, or a reload)", () => {
    const store = createAppLockStore();
    expect(store.getState().status).toBeNull();
    expect(appLockPhaseOf(store.getState())).toBe("unknown");
    expect(appLockCovers(store.getState())).toBe(true);
  });

  it("tells the four phases apart", () => {
    const phase = (overrides: Partial<AppLockStatus>) => {
      const store = createAppLockStore();
      store.getState().apply(status(overrides));
      return appLockPhaseOf(store.getState());
    };
    expect(phase({ passwordSet: false })).toBe("open");
    expect(phase({ passwordSet: true, locked: false })).toBe("open");
    expect(phase({ locked: true })).toBe("locked");
    // A start with a password: the keys are sealed, and that implies locked.
    expect(phase({ locked: true, keysSealed: true })).toBe("sealed");
  });

  it("covers the app in every phase but open", () => {
    const covers = (overrides: Partial<AppLockStatus>) => {
      const store = createAppLockStore();
      store.getState().apply(status(overrides));
      return appLockCovers(store.getState());
    };
    expect(covers({ passwordSet: false })).toBe(false);
    expect(covers({ locked: true })).toBe(true);
    expect(covers({ locked: true, keysSealed: true })).toBe(true);
  });

  it("takes the newer status by seq and never an older one", () => {
    const store = createAppLockStore();
    store.getState().apply(status({ seq: 5, locked: true }));
    store.getState().apply(status({ seq: 3, locked: false }));
    expect(store.getState().status?.seq).toBe(5);
    expect(appLockPhaseOf(store.getState())).toBe("locked");
    store.getState().apply(status({ seq: 6, locked: false }));
    expect(appLockPhaseOf(store.getState())).toBe("open");
  });

  it("takes a status of the same seq (the same fact, read twice)", () => {
    const store = createAppLockStore();
    store.getState().apply(status({ seq: 2, retryAtMs: null }));
    store.getState().apply(status({ seq: 2, retryAtMs: 900 }));
    expect(store.getState().status?.retryAtMs).toBe(900);
  });

  it("does not let a late read undo the event that came before it", () => {
    const store = createAppLockStore();
    // The lock event (seq 4) beats the read that started before it (seq 3) to the store.
    store.getState().apply(status({ seq: 4, locked: true }));
    store.getState().apply(status({ seq: 3, locked: false }));
    expect(appLockPhaseOf(store.getState())).toBe("locked");
  });

  it("follows a password that went away, whichever way it did (another window, a removal)", () => {
    const store = createAppLockStore();
    store.getState().apply(status({ seq: 1, locked: true }));
    expect(appLockPhaseOf(store.getState())).toBe("locked");
    store.getState().apply(status({ seq: 2, passwordSet: false, locked: false }));
    expect(appLockPhaseOf(store.getState())).toBe("open");
    expect(store.getState().status?.passwordSet).toBe(false);
  });

  it("says the status is unreadable only while none is known, and clears it on any status", () => {
    const store = createAppLockStore();
    store.getState().markUnreadable();
    expect(appLockPhaseOf(store.getState())).toBe("failed");
    store.getState().markReading();
    expect(appLockPhaseOf(store.getState())).toBe("unknown");
    store.getState().markUnreadable();
    store.getState().apply(status());
    expect(store.getState().unreadable).toBe(false);
    store.getState().markUnreadable();
    expect(store.getState().unreadable).toBe(false);
    expect(appLockPhaseOf(store.getState())).toBe("open");
  });
});
