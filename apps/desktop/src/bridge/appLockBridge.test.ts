import { snapshotFixture } from "./boundaryValidation.fixtures";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  APP_LOCK_CHANGED_EVENT,
  appLockRefusal,
  followAppLock,
  getAppLockStatus,
  listenForAppLock,
  lockApp,
  removeAppPassword,
  setAppPassword,
  unlockApp,
} from "./appLockBridge";
import { createAccount, importAccount } from "./backend";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

function status(overrides: Record<string, unknown> = {}) {
  return {
    passwordSet: true,
    locked: false,
    keysSealed: false,
    retryAtMs: null,
    seq: 1,
    ...overrides,
  };
}

type EventHandler = (event: { payload: unknown }) => void;

function lastHandler(): EventHandler {
  const calls = vi.mocked(listen).mock.calls as unknown as [string, EventHandler][];
  const [event, handler] = calls[calls.length - 1];
  expect(event).toBe(APP_LOCK_CHANGED_EVENT);
  return handler;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("the app lock commands", () => {
  it("read the status without a password, locked at a start and backed off", async () => {
    const none = status({ passwordSet: false });
    vi.mocked(invoke).mockResolvedValue(none);
    await expect(getAppLockStatus()).resolves.toEqual(none);
    expect(invoke).toHaveBeenCalledWith("app_password_status");

    const sealed = status({ locked: true, keysSealed: true, retryAtMs: 1_700_000_000_250 });
    vi.mocked(invoke).mockResolvedValue(sealed);
    await expect(getAppLockStatus()).resolves.toEqual(sealed);
  });

  it.each([
    ["a missing field", { passwordSet: true, locked: false, keysSealed: false, seq: 1 }],
    ["an extra field", status({ extra: true })],
    ["a lock without a password", status({ passwordSet: false, locked: true })],
    ["sealed keys behind an open UI", status({ keysSealed: true })],
    ["a negative backoff", status({ retryAtMs: -1 })],
    ["a fractional seq", status({ seq: 1.5 })],
  ])("refuse a status with %s", async (_label, value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(getAppLockStatus()).rejects.toThrow();
  });

  it("send the passwords under the command's own argument names", async () => {
    vi.mocked(invoke).mockResolvedValue(status());
    await setAppPassword(null, "first");
    expect(invoke).toHaveBeenLastCalledWith("app_password_set", {
      currentPassword: null,
      newPassword: "first",
    });
    await setAppPassword("first", "second");
    expect(invoke).toHaveBeenLastCalledWith("app_password_set", {
      currentPassword: "first",
      newPassword: "second",
    });
    await removeAppPassword("second");
    expect(invoke).toHaveBeenLastCalledWith("app_password_remove", { currentPassword: "second" });
    await unlockApp("second");
    expect(invoke).toHaveBeenLastCalledWith("app_unlock", { password: "second" });
    vi.mocked(invoke).mockResolvedValue(status({ locked: true }));
    await expect(lockApp()).resolves.toEqual(status({ locked: true }));
    expect(invoke).toHaveBeenLastCalledWith("app_lock");
  });

  it("pass a password to account creation and import only when one is chosen", async () => {
    vi.mocked(invoke).mockImplementation(async (command) => command === "create_account"
      ? { snapshot: snapshotFixture, verificationPositions: [0, 1, 2], backupWords: "test words" }
      : snapshotFixture);
    await createAccount();
    expect(invoke).toHaveBeenLastCalledWith("create_account");
    await createAccount("chosen");
    expect(invoke).toHaveBeenLastCalledWith("create_account", { password: "chosen" });
    await importAccount("words");
    expect(invoke).toHaveBeenLastCalledWith("import_account", { words: "words" });
    await importAccount("words", "chosen");
    expect(invoke).toHaveBeenLastCalledWith("import_account", {
      words: "words",
      password: "chosen",
    });
  });

  it("read a refusal's code and backoff", () => {
    expect(appLockRefusal({ code: "app_password_wrong", retryAtMs: 1_250 })).toEqual({
      code: "app_password_wrong",
      retryAtMs: 1_250,
    });
    expect(appLockRefusal({ code: "app_locked" })).toEqual({ code: "app_locked", retryAtMs: null });
    expect(appLockRefusal({ code: "app_password_throttled", retryAtMs: "soon" })).toEqual({
      code: "app_password_throttled",
      retryAtMs: null,
    });
    expect(appLockRefusal("gone")).toEqual({ code: "backend_unavailable", retryAtMs: null });
  });
});

describe("the app lock event", () => {
  it("hands on well-formed events and drops malformed ones", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onStatus = vi.fn();
    await expect(listenForAppLock(onStatus)).resolves.toBe(unlisten);
    const handler = lastHandler();
    handler({ payload: status({ locked: true, seq: 2 }) });
    handler({ payload: status({ locked: "yes" }) });
    handler({ payload: null });
    expect(onStatus.mock.calls).toEqual([[status({ locked: true, seq: 2 })]]);
  });

  it("is followed from the first read on, and a late read never undoes a newer event", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    let answer: (value: unknown) => void = () => undefined;
    vi.mocked(invoke).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const onStatus = vi.fn();
    const stop = followAppLock(onStatus);
    await Promise.resolve();
    const handler = lastHandler();

    handler({ payload: status({ locked: true, seq: 3 }) });
    answer(status({ seq: 2 }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(onStatus.mock.calls).toEqual([[status({ locked: true, seq: 3 })]]);

    handler({ payload: status({ seq: 4 }) });
    stop();
    handler({ payload: status({ locked: true, seq: 5 }) });
    expect(onStatus.mock.calls).toEqual([
      [status({ locked: true, seq: 3 })],
      [status({ seq: 4 })],
    ]);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
