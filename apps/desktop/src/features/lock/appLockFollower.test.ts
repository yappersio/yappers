import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { appLockPhaseOf, createAppLockStore } from "./appLockStore";
import {
  READS_BEFORE_UNREADABLE,
  STATUS_GRACE_MS,
  STATUS_RETRY_MS,
  startAppLockFollower,
} from "./appLockFollower";

function status(overrides: Partial<AppLockStatus> = {}): AppLockStatus {
  return { passwordSet: true, locked: true, keysSealed: false, retryAtMs: null, seq: 1, ...overrides };
}

/** A clock of pending timers the test advances by hand. */
function fakeTimers() {
  let now = 0;
  let nextHandle = 1;
  const pending = new Map<number, { at: number; run(): void }>();
  return {
    setTimer(run: () => void, ms: number) {
      const handle = nextHandle;
      nextHandle += 1;
      pending.set(handle, { at: now + ms, run });
      return handle;
    },
    clearTimer(handle: unknown) {
      pending.delete(handle as number);
    },
    async advance(ms: number) {
      const end = now + ms;
      for (;;) {
        const due = [...pending.entries()]
          .filter(([, timer]) => timer.at <= end)
          .sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        pending.delete(due[0]);
        now = due[1].at;
        due[1].run();
        await Promise.resolve();
        await Promise.resolve();
      }
      now = end;
    },
    count: () => pending.size,
  };
}

function setup(read: () => Promise<AppLockStatus>) {
  const store = createAppLockStore();
  const timers = fakeTimers();
  let onStatus: (status: AppLockStatus) => void = () => undefined;
  const stopFollowing = vi.fn();
  const follower = startAppLockFollower({
    store,
    follow(handler) {
      onStatus = handler;
      return stopFollowing;
    },
    read,
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });
  return { store, timers, follower, stopFollowing, emit: (next: AppLockStatus) => onStatus(next) };
}

describe("the app lock follower", () => {
  it("puts the statuses it follows into the store", () => {
    const { store, emit } = setup(() => new Promise(() => undefined));
    emit(status({ seq: 3, locked: false }));
    expect(store.getState().status?.seq).toBe(3);
    expect(appLockPhaseOf(store.getState())).toBe("open");
  });

  it("reads the status itself when none arrived within the grace", async () => {
    const read = vi.fn(async () => status({ seq: 2 }));
    const { store, timers } = setup(read);
    await timers.advance(STATUS_GRACE_MS - 1);
    expect(read).not.toHaveBeenCalled();
    await timers.advance(1);
    expect(read).toHaveBeenCalledOnce();
    expect(store.getState().status?.seq).toBe(2);
  });

  it("does not read again once a status is known", async () => {
    const read = vi.fn(async () => status());
    const { timers, emit } = setup(read);
    emit(status({ seq: 1 }));
    await timers.advance(STATUS_GRACE_MS * 3);
    expect(read).not.toHaveBeenCalled();
    expect(timers.count()).toBe(0);
  });

  it("calls the status unreadable after two failed reads, and keeps trying", async () => {
    let calls = 0;
    const read = vi.fn(async () => {
      calls += 1;
      if (calls <= READS_BEFORE_UNREADABLE) throw new Error("down");
      return status({ seq: 9, locked: false });
    });
    const { store, timers } = setup(read);
    await timers.advance(STATUS_GRACE_MS);
    expect(appLockPhaseOf(store.getState())).toBe("unknown");
    await timers.advance(STATUS_RETRY_MS);
    expect(appLockPhaseOf(store.getState())).toBe("failed");
    await timers.advance(STATUS_RETRY_MS);
    expect(appLockPhaseOf(store.getState())).toBe("open");
  });

  it("reads at once on refresh, and stops calling the status unreadable while it does", async () => {
    let fail = true;
    const read = vi.fn(async () => {
      if (fail) throw new Error("down");
      return status({ seq: 4 });
    });
    const { store, timers, follower } = setup(read);
    await timers.advance(STATUS_GRACE_MS + STATUS_RETRY_MS);
    expect(appLockPhaseOf(store.getState())).toBe("failed");
    fail = false;
    const refreshing = follower.refresh();
    expect(appLockPhaseOf(store.getState())).toBe("unknown");
    await refreshing;
    expect(store.getState().status?.seq).toBe(4);
  });

  it("stops following and reading when it is stopped", async () => {
    const read = vi.fn(async () => status());
    const { follower, timers, stopFollowing } = setup(read);
    follower.stop();
    expect(stopFollowing).toHaveBeenCalledOnce();
    await timers.advance(STATUS_GRACE_MS * 2);
    expect(read).not.toHaveBeenCalled();
  });

  it("ignores a read that answers after it was stopped", async () => {
    let answer: (value: AppLockStatus) => void = () => undefined;
    const read = () => new Promise<AppLockStatus>((resolve) => (answer = resolve));
    const { store, timers, follower } = setup(read);
    await timers.advance(STATUS_GRACE_MS);
    follower.stop();
    answer(status({ seq: 8 }));
    await Promise.resolve();
    expect(store.getState().status).toBeNull();
  });
});
