import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { createLockAction, createLockByHand, type LockActionDeps, type LockByHandDeps } from "./lockAction";
import type { LiveOnDevice } from "./lockedCalls";

function status(overrides: Partial<AppLockStatus> = {}): AppLockStatus {
  return { passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 1, ...overrides };
}

function setup(initial: AppLockStatus | null, overrides: Partial<LockActionDeps> = {}) {
  let current = initial;
  const deps: LockActionDeps = {
    status: () => current,
    lock: vi.fn(async () => status({ locked: true, seq: 2 })),
    applyStatus: vi.fn((next: AppLockStatus) => void (current = next)),
    refreshStatus: vi.fn(),
    notifyFailure: vi.fn(),
    ...overrides,
  };
  return { lockNow: createLockAction(deps), deps };
}

describe("locking the app", () => {
  it("does nothing without an app password, so the app works as it always did", async () => {
    const { lockNow, deps } = setup(status({ passwordSet: false }));
    expect(await lockNow()).toBe("unavailable");
    expect(deps.lock).not.toHaveBeenCalled();
    expect(deps.notifyFailure).not.toHaveBeenCalled();
  });

  it("does nothing before the lock is known", async () => {
    const { lockNow, deps } = setup(null);
    expect(await lockNow()).toBe("unavailable");
    expect(deps.lock).not.toHaveBeenCalled();
  });

  it("locks with a password set, and hands the status on", async () => {
    const { lockNow, deps } = setup(status());
    expect(await lockNow()).toBe("locked");
    expect(deps.lock).toHaveBeenCalledOnce();
    expect(deps.applyStatus).toHaveBeenCalledWith(status({ locked: true, seq: 2 }));
  });

  it("knows it is locked already", async () => {
    const { lockNow, deps } = setup(status({ locked: true }));
    expect(await lockNow()).toBe("already");
    expect(deps.lock).not.toHaveBeenCalled();
  });

  it("asks the backend once for a double press, or a press racing the idle timer", async () => {
    let finish: (value: AppLockStatus) => void = () => undefined;
    const { lockNow, deps } = setup(status(), {
      lock: vi.fn(() => new Promise<AppLockStatus>((resolve) => (finish = resolve))),
    });
    const first = lockNow();
    const second = lockNow();
    expect(deps.lock).toHaveBeenCalledOnce();
    finish(status({ locked: true, seq: 2 }));
    expect(await first).toBe("locked");
    expect(await second).toBe("locked");
    // Locked now, so a press after it is not a second lock.
    expect(await lockNow()).toBe("already");
    expect(deps.lock).toHaveBeenCalledOnce();
  });

  it("reads the status again when the password went away meanwhile", async () => {
    const { lockNow, deps } = setup(status(), {
      lock: vi.fn(async () => {
        throw { code: "app_password_not_set" };
      }),
    });
    expect(await lockNow()).toBe("unavailable");
    expect(deps.refreshStatus).toHaveBeenCalledOnce();
    expect(deps.notifyFailure).not.toHaveBeenCalled();
  });

  it("says so when the backend refuses, and can be tried again", async () => {
    let fail = true;
    const { lockNow, deps } = setup(status(), {
      lock: vi.fn(async () => {
        if (fail) throw { code: "app_password_failed" };
        return status({ locked: true, seq: 3 });
      }),
    });
    expect(await lockNow()).toBe("failed");
    expect(deps.notifyFailure).toHaveBeenCalledOnce();
    fail = false;
    expect(await lockNow()).toBe("locked");
  });
});

describe("locking by hand while this device streams (issue #133)", () => {
  function byHand(live: LiveOnDevice, answer: "confirmed" | "cancelled", initial = status()) {
    const order: string[] = [];
    const deps: LockByHandDeps = {
      lock: vi.fn(async () => { order.push("lock"); return "locked" as const; }),
      status: () => initial,
      live: () => live,
      confirm: vi.fn(async () => { order.push("ask"); return { status: answer }; }),
      question: vi.fn(({ stream, inCall }) => ({
        title: "Lock?", description: `${stream}:${inCall}`, confirmLabel: "Lock",
      })),
      endStream: vi.fn(async () => void order.push("end")),
    };
    return { lock: createLockByHand(deps), deps, order };
  }

  it("locks at once with no stream, a call included: the call keeps running behind the lock", async () => {
    const { lock, deps } = byHand({ inCall: true, stream: null }, "confirmed");
    expect(await lock()).toBe("locked");
    expect(deps.confirm).not.toHaveBeenCalled();
    expect(deps.endStream).not.toHaveBeenCalled();
  });

  it("asks first while streaming; Lock ends the stream cleanly, then locks", async () => {
    const { lock, deps, order } = byHand({ inCall: true, stream: "screen" }, "confirmed");
    expect(await lock()).toBe("locked");
    expect(deps.question).toHaveBeenCalledWith({ inCall: true, stream: "screen" });
    expect(order).toEqual(["ask", "end", "lock"]);
  });

  it("Cancel keeps the stream and the app open", async () => {
    const { lock, deps } = byHand({ inCall: false, stream: "camera" }, "cancelled");
    expect(await lock()).toBe("kept");
    expect(deps.endStream).not.toHaveBeenCalled();
    expect(deps.lock).not.toHaveBeenCalled();
  });

  it("asks nothing without a password, or when already locked", async () => {
    for (const current of [status({ passwordSet: false }), status({ locked: true }), null]) {
      const { lock, deps } = byHand({ inCall: false, stream: "screen" }, "confirmed", current as AppLockStatus);
      await lock();
      expect(deps.confirm).not.toHaveBeenCalled();
      expect(deps.lock).toHaveBeenCalledOnce();
    }
  });

  it("a second press while the question is open is the same question", async () => {
    const { lock, deps } = byHand({ inCall: false, stream: "screen" }, "confirmed");
    const first = lock();
    const second = lock();
    expect(second).toBe(first);
    await first;
    expect(deps.confirm).toHaveBeenCalledOnce();
  });
});
