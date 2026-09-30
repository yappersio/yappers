import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { createUnlockController, type UnlockDeps } from "./unlockController";

const UNLOCKED: AppLockStatus = {
  passwordSet: true,
  locked: false,
  keysSealed: false,
  retryAtMs: null,
  seq: 7,
};

function setup(overrides: Partial<UnlockDeps> = {}) {
  let now = 1_000_000;
  const deps: UnlockDeps = {
    unlock: vi.fn(async () => UNLOCKED),
    now: () => now,
    applyStatus: vi.fn(),
    refreshStatus: vi.fn(),
    stillLocked: () => true,
    ...overrides,
  };
  const controller = createUnlockController(deps);
  return { controller, deps, setNow: (value: number) => (now = value), getNow: () => now };
}

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("the unlock prompt", () => {
  it("unlocks with the right password and hands the status on", async () => {
    const { controller, deps } = setup();
    expect(await controller.submit("hunter22", null)).toBe("unlocked");
    expect(deps.unlock).toHaveBeenCalledWith("hunter22");
    expect(deps.applyStatus).toHaveBeenCalledWith(UNLOCKED);
    expect(controller.getState()).toEqual({ pending: false, problem: null });
  });

  it("keeps a wrong entry's refusal with the wait the backend named", async () => {
    const { controller, deps } = setup({
      unlock: vi.fn(async () => {
        throw { code: "app_password_wrong", retryAtMs: 1_004_000 };
      }),
    });
    expect(await controller.submit("nope", null)).toBe("refused");
    expect(controller.getState()).toEqual({
      pending: false,
      problem: { code: "app_password_wrong", retryAtMs: 1_004_000 },
    });
    expect(deps.applyStatus).not.toHaveBeenCalled();
    expect(deps.refreshStatus).not.toHaveBeenCalled();
  });

  it("sends nothing while the refusal's wait runs, and sends again once it ended", async () => {
    const { controller, deps, setNow } = setup({
      unlock: vi.fn(async () => {
        throw { code: "app_password_wrong", retryAtMs: 1_004_000 };
      }),
    });
    await controller.submit("nope", null);
    expect(await controller.submit("again", null)).toBe("waiting");
    expect(deps.unlock).toHaveBeenCalledTimes(1);
    setNow(1_004_000);
    expect(await controller.submit("again", null)).toBe("refused");
    expect(deps.unlock).toHaveBeenCalledTimes(2);
  });

  it("sends nothing while the status's own backoff runs (a wait a restart left behind)", async () => {
    const { controller, deps, setNow } = setup();
    expect(await controller.submit("hunter22", 1_030_000)).toBe("waiting");
    expect(deps.unlock).not.toHaveBeenCalled();
    setNow(1_030_000);
    expect(await controller.submit("hunter22", 1_030_000)).toBe("unlocked");
  });

  it("does not send a password that could not be one, and says why", async () => {
    const { controller, deps } = setup();
    expect(await controller.submit("", null)).toBe("invalid");
    expect(controller.getState().problem).toEqual({ code: "app_password_empty", retryAtMs: null });
    expect(await controller.submit("x".repeat(1025), null)).toBe("invalid");
    expect(controller.getState().problem).toEqual({ code: "app_password_too_long", retryAtMs: null });
    expect(deps.unlock).not.toHaveBeenCalled();
  });

  it("takes one entry at a time: a double click or a second Enter is ignored", async () => {
    const first = deferred<AppLockStatus>();
    const { controller, deps } = setup({ unlock: vi.fn(() => first.promise) });
    const one = controller.submit("hunter22", null);
    expect(controller.getState().pending).toBe(true);
    expect(await controller.submit("hunter22", null)).toBe("busy");
    expect(deps.unlock).toHaveBeenCalledTimes(1);
    first.resolve(UNLOCKED);
    expect(await one).toBe("unlocked");
    expect(controller.getState().pending).toBe(false);
  });

  it("drops a refusal that arrives after the app was unlocked elsewhere", async () => {
    let locked = true;
    const late = deferred<AppLockStatus>();
    const { controller } = setup({ unlock: vi.fn(() => late.promise), stillLocked: () => locked });
    const entry = controller.submit("hunter22", null);
    locked = false;
    late.reject({ code: "app_password_wrong", retryAtMs: 1_100_000 });
    expect(await entry).toBe("refused");
    expect(controller.getState()).toEqual({ pending: false, problem: null });
  });

  it("asks for a fresh status when a refusal says the lock state is not what the screen shows", async () => {
    for (const code of ["app_password_not_set", "app_password_conflict", "app_locked"]) {
      const { controller, deps } = setup({
        unlock: vi.fn(async () => {
          throw { code };
        }),
      });
      await controller.submit("hunter22", null);
      expect(deps.refreshStatus, code).toHaveBeenCalledOnce();
    }
  });

  it("treats a rejection that is no refusal as the service not answering", async () => {
    const { controller } = setup({
      unlock: vi.fn(async () => {
        throw new Error("boom");
      }),
    });
    await controller.submit("hunter22", null);
    expect(controller.getState().problem).toEqual({ code: "backend_unavailable", retryAtMs: null });
  });

  it("forgets the last refusal when the person types again, but never while an entry is out", async () => {
    const { controller } = setup({
      unlock: vi.fn(async () => {
        throw { code: "app_password_wrong", retryAtMs: null };
      }),
    });
    await controller.submit("nope", null);
    controller.clearProblem();
    expect(controller.getState().problem).toBeNull();

    const out = deferred<AppLockStatus>();
    const busy = setup({ unlock: vi.fn(() => out.promise) });
    void busy.controller.submit("hunter22", null);
    busy.controller.clearProblem();
    expect(busy.controller.getState().pending).toBe(true);
  });

  it("tells its listeners each change", async () => {
    const { controller } = setup();
    const listener = vi.fn();
    const stop = controller.subscribe(listener);
    await controller.submit("hunter22", null);
    expect(listener).toHaveBeenCalledTimes(2);
    stop();
    await controller.submit("hunter22", null);
    expect(listener).toHaveBeenCalledTimes(2);
  });

  // The duress password (test round 1, T44) wipes instead of unlocking, and its call never
  // settles. The prompt then has to look exactly like an unlock that is still running: the same
  // busy state, no notice, no message about time, nothing to tell it from a slow key derivation.
  it("stays exactly as a running unlock looks when the call never settles", async () => {
    const { controller, deps } = setup({ unlock: vi.fn(() => new Promise<AppLockStatus>(() => undefined)) });
    const listener = vi.fn();
    controller.subscribe(listener);
    void controller.submit("the-duress-password", null);
    const whileRunning = controller.getState();
    expect(whileRunning).toEqual({ pending: true, problem: null });
    // Time passes -- minutes of it -- and the prompt changes by nothing.
    vi.useFakeTimers();
    vi.advanceTimersByTime(10 * 60_000);
    vi.useRealTimers();
    expect(controller.getState()).toBe(whileRunning);
    expect(await controller.submit("again", null)).toBe("busy");
    expect(deps.applyStatus).not.toHaveBeenCalled();
    expect(deps.refreshStatus).not.toHaveBeenCalled();
    // One notification: the entry going out. Nothing else ever touched the state.
    expect(listener).toHaveBeenCalledTimes(1);
  });
});
