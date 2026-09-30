import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { createLockAction, type LockActionDeps } from "./lockAction";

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
