// The preview's app lock (`e2e/preview/app-lock-backend.mjs`) through the real bridge parsers: every
// mocked answer and event must be a status the bridge accepts, and the mock must keep the backend's
// rules the lock screen shows (a password set or removed needs the app unlocked, a wrong entry backs
// the next off and changes no `seq`, every change is announced with a newer `seq`).

import { describe, expect, it } from "vitest";

import {
  createAppLockBackend,
  PREVIEW_APP_PASSWORD,
  readLockParams,
  type AppLockParams,
} from "../../e2e/preview/app-lock-backend.mjs";
import { appLockRefusal, parseAppLockStatus, type AppLockStatus } from "../bridge/appLockBridge";

function setup(mode: AppLockParams["mode"] = "set", failures = 0) {
  let now = 1_000_000;
  const events: { event: string; payload: unknown }[] = [];
  const backend = createAppLockBackend({
    emit: (event, payload) => events.push({ event, payload }),
    params: {
      mode,
      failures,
      indicators: { mirroredSpaces: 0, heldBackups: 0, privateMode: false },
    },
    pause: async () => undefined,
    now: () => now,
  });
  const status = async () => parseAppLockStatus(await backend.invoke("app_password_status"));
  const call = async (command: string, args: Record<string, unknown> = {}): Promise<AppLockStatus> =>
    parseAppLockStatus(await backend.invoke(command, args));
  const refusal = async (command: string, args: Record<string, unknown> = {}) => {
    try {
      await backend.invoke(command, args);
    } catch (error) {
      return appLockRefusal(error);
    }
    throw new Error("expected a refusal");
  };
  return { backend, events, status, call, refusal, advance: (ms: number) => (now += ms), clock: () => now };
}

describe("where a preview device starts", () => {
  it("reads the URL: no password, unlocked, locked, or a fresh start with the keys sealed", async () => {
    const none = { mirroredSpaces: 0, heldBackups: 0, privateMode: false };
    expect(readLockParams("")).toEqual({ mode: "none", failures: 0, indicators: none });
    expect(readLockParams("?lock=nonsense")).toEqual({ mode: "none", failures: 0, indicators: none });
    expect(readLockParams("?lock=sealed&failures=3")).toEqual({
      mode: "sealed",
      failures: 3,
      indicators: none,
    });
    expect(readLockParams("?lock=locked&failures=-2")).toEqual({
      mode: "locked",
      failures: 0,
      indicators: none,
    });
    expect(readLockParams("?lock=locked&mirrors=2&backups=1&private=1")).toEqual({
      mode: "locked",
      failures: 0,
      indicators: { mirroredSpaces: 2, heldBackups: 1, privateMode: true },
    });
    expect((await setup("none").status())).toMatchObject({ passwordSet: false, locked: false });
    expect((await setup("set").status())).toMatchObject({ passwordSet: true, locked: false });
    expect((await setup("locked").status())).toMatchObject({ locked: true, keysSealed: false });
    expect((await setup("sealed").status())).toMatchObject({ locked: true, keysSealed: true });
  });

  it("starts a device with failures behind it already backed off", async () => {
    const { status, clock } = setup("sealed", 5);
    expect((await status()).retryAtMs).toBe(clock() + 4_000);
  });

  it("handles the six commands and no other", () => {
    const { backend } = setup();
    for (const command of [
      "app_password_status",
      "app_password_set",
      "app_password_remove",
      "app_unlock",
      "app_lock",
      "lock_indicators",
    ]) {
      expect(backend.handles(command)).toBe(true);
    }
    expect(backend.handles("get_app_snapshot")).toBe(false);
  });

  it("answers the lock's content-free indicators (#171)", async () => {
    const backend = createAppLockBackend({
      emit: () => undefined,
      params: {
        mode: "locked",
        failures: 0,
        indicators: { mirroredSpaces: 3, heldBackups: 1, privateMode: true },
      },
    });
    await expect(backend.invoke("lock_indicators")).resolves.toEqual({
      mirroredSpaces: 3,
      heldBackups: 1,
      privateMode: true,
    });
  });
});

describe("unlocking", () => {
  it("unlocks with the password, opens the sealed keys, and announces it with a newer seq", async () => {
    const { call, events, status } = setup("sealed");
    const before = await status();
    const unlocked = await call("app_unlock", { password: PREVIEW_APP_PASSWORD });
    expect(unlocked).toMatchObject({ locked: false, keysSealed: false });
    expect(unlocked.seq).toBeGreaterThan(before.seq);
    expect(events).toHaveLength(1);
    expect(events[0]?.event).toBe("app-lock-changed");
    expect(parseAppLockStatus(events[0]?.payload)).toEqual(unlocked);
  });

  it("backs off after a wrong entry, doubling, and changes neither seq nor sends an event", async () => {
    const { call, refusal, events, status, advance, clock } = setup("locked");
    const seq = (await status()).seq;
    const first = await refusal("app_unlock", { password: "nope" });
    expect(first).toEqual({ code: "app_password_wrong", retryAtMs: clock() + 250 });
    // Inside the wait every entry, even the right one, is refused as throttled.
    expect(await refusal("app_unlock", { password: PREVIEW_APP_PASSWORD })).toEqual({
      code: "app_password_throttled",
      retryAtMs: first.retryAtMs,
    });
    advance(250);
    const second = await refusal("app_unlock", { password: "nope" });
    expect(second.retryAtMs).toBe(clock() + 500);
    expect((await status()).seq).toBe(seq);
    expect(events).toHaveLength(0);
    advance(500);
    expect(await call("app_unlock", { password: PREVIEW_APP_PASSWORD })).toMatchObject({
      locked: false,
      retryAtMs: null,
    });
  });

  it("caps the wait at five minutes", async () => {
    const { refusal, clock } = setup("locked", 31);
    // 31 failures already behind it: the wait is the cap, from the moment of the last one.
    const refused = await refusal("app_unlock", { password: PREVIEW_APP_PASSWORD });
    expect(refused.code).toBe("app_password_throttled");
    expect(refused.retryAtMs).toBe(clock() + 300_000);
  });

  it("refuses an empty or over-long password before it looks at the device", async () => {
    const { refusal } = setup("locked");
    expect((await refusal("app_unlock", { password: "" })).code).toBe("app_password_empty");
    expect((await refusal("app_unlock", { password: "x".repeat(1025) })).code).toBe("app_password_too_long");
  });

  it("has nothing to unlock without a password", async () => {
    expect((await setup("none").refusal("app_unlock", { password: "anything" })).code).toBe("app_password_not_set");
  });
});

describe("locking", () => {
  it("locks an unlocked device, keeps the keys open, and announces it", async () => {
    const { call, events } = setup("set");
    const locked = await call("app_lock");
    expect(locked).toMatchObject({ locked: true, keysSealed: false });
    expect(events).toHaveLength(1);
  });

  it("has nothing to lock without a password", async () => {
    expect((await setup("none").refusal("app_lock")).code).toBe("app_password_not_set");
  });

  it("locks and unlocks from outside, as a second window would", async () => {
    const { backend, events, status } = setup("set");
    backend.outside.lock();
    expect(await status()).toMatchObject({ locked: true });
    backend.outside.unlock();
    expect(await status()).toMatchObject({ locked: false });
    backend.outside.removePassword();
    expect(await status()).toMatchObject({ passwordSet: false, locked: false });
    expect(events.map((entry) => parseAppLockStatus(entry.payload).seq)).toEqual([1, 2, 3]);
  });
});

describe("setting, changing and removing the password", () => {
  it("sets a password on a device without one, and nothing else needs the current one", async () => {
    const { call, status } = setup("none");
    const set = await call("app_password_set", { currentPassword: null, newPassword: "correct horse" });
    expect(set).toMatchObject({ passwordSet: true, locked: false });
    expect(await status()).toEqual(set);
  });

  it("needs the current password to change it, and refuses a wrong one with a wait", async () => {
    const { refusal, clock } = setup("set");
    expect((await refusal("app_password_set", { currentPassword: null, newPassword: "new one" })).code).toBe(
      "app_password_current_required",
    );
    expect(await refusal("app_password_set", { currentPassword: "wrong", newPassword: "new one" })).toEqual({
      code: "app_password_wrong",
      retryAtMs: clock() + 250,
    });
  });

  it("stops the old password working once it was changed", async () => {
    const { call, refusal } = setup("set");
    await call("app_password_set", { currentPassword: PREVIEW_APP_PASSWORD, newPassword: "new one" });
    await call("app_lock");
    expect((await refusal("app_unlock", { password: PREVIEW_APP_PASSWORD })).code).toBe("app_password_wrong");
  });

  it("removes the password with the current one, and the device is open again", async () => {
    const { call } = setup("set");
    const removed = await call("app_password_remove", { currentPassword: PREVIEW_APP_PASSWORD });
    expect(removed).toMatchObject({ passwordSet: false, locked: false, keysSealed: false });
  });

  it("refuses a set, a change and a removal while the app is locked", async () => {
    const { refusal } = setup("locked");
    expect((await refusal("app_password_set", { currentPassword: PREVIEW_APP_PASSWORD, newPassword: "x1" })).code).toBe(
      "app_locked",
    );
    expect((await refusal("app_password_remove", { currentPassword: PREVIEW_APP_PASSWORD })).code).toBe("app_locked");
  });

  it("has no password to remove on a device without one", async () => {
    expect((await setup("none").refusal("app_password_remove", { currentPassword: "x" })).code).toBe(
      "app_password_not_set",
    );
  });
});
