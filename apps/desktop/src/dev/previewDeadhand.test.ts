// The preview's deadhand (`e2e/preview/deadhand-backend.mjs`) through the real bridge parsers: every
// mocked answer and event must be a status the bridge accepts, and the mock must keep the backend's
// rules the settings screen shows (a trigger needs an app password, a change needs the app unlocked
// and the password, turning one on needs the recovery proof, the duress password wipes at the unlock
// prompt and is refused as the app password, the panic prompt refuses while the trigger is off,
// removing the app password turns every trigger off, every change is announced with a newer `seq`).

import { describe, expect, it, vi } from "vitest";

import {
  createAppLockBackend,
  PREVIEW_APP_PASSWORD,
  type AppLockParams,
} from "../../e2e/preview/app-lock-backend.mjs";
import {
  createDeadhandBackend,
  PREVIEW_DURESS_PASSWORD,
  PREVIEW_PANIC_SHORTCUT,
  PREVIEW_RECOVERY_PHRASE,
  readDeadhandParams,
  type DeadhandParams,
} from "../../e2e/preview/deadhand-backend.mjs";
import { appLockRefusal } from "../bridge/appLockBridge";
import { parseDeadhandStatus, type DeadhandStatus } from "../bridge/deadhandBridge";

const DAY_MS = 24 * 60 * 60 * 1_000;
const PASSWORD = { password: PREVIEW_APP_PASSWORD };
const DEVICE = { kind: "otherDevice" };

function setup(search = "", lock: AppLockParams["mode"] = "set") {
  let now = 1_000_000;
  const events: { event: string; payload: unknown }[] = [];
  const emit = (event: string, payload: unknown) => events.push({ event, payload });
  const appLock = createAppLockBackend({
    emit,
    params: {
      mode: lock,
      failures: 0,
      indicators: { mirroredSpaces: 0, heldBackups: 0, privateMode: false },
    },
    pause: async () => undefined,
    now: () => now,
  });
  const wipes = vi.fn();
  const params: DeadhandParams = readDeadhandParams(search);
  const backend = createDeadhandBackend({
    emit,
    appLock,
    params,
    onWipe: wipes,
    pause: async () => undefined,
    now: () => now,
  });
  const status = async () => parseDeadhandStatus(await backend.invoke("deadhand_status"));
  const call = async (
    command: string,
    args: Record<string, unknown> = {},
  ): Promise<DeadhandStatus> => parseDeadhandStatus(await backend.invoke(command, args));
  const refusal = async (command: string, args: Record<string, unknown> = {}) => {
    try {
      await backend.invoke(command, args);
    } catch (error) {
      return appLockRefusal(error);
    }
    throw new Error("expected a refusal");
  };
  const deadhandEvents = () => events.filter((entry) => entry.event === "deadhand-changed");
  return {
    backend,
    appLock,
    events,
    deadhandEvents,
    wipes,
    status,
    call,
    refusal,
    advance: (ms: number) => (now += ms),
    clock: () => now,
  };
}

/** Three words of the preview phrase at `positions`. */
function words(positions: [number, number, number]) {
  return {
    kind: "words",
    positions,
    words: positions.map((position) => PREVIEW_RECOVERY_PHRASE[position]),
  };
}

describe("where a preview device starts", () => {
  it("reads the URL: the triggers on, the words, another device, a busy key", () => {
    expect(readDeadhandParams("")).toEqual({
      panic: false,
      duress: false,
      inactivity: false,
      words: true,
      otherDevice: true,
      shortcutBusy: false,
    });
    const search = "?deadhand=panic,inactivity&words=none&otherDevice=none&shortcut=busy";
    expect(readDeadhandParams(search)).toEqual({
      panic: true,
      duress: false,
      inactivity: true,
      words: false,
      otherDevice: false,
      shortcutBusy: true,
    });
  });

  it("starts with the triggers the URL names on, all through the bridge's parser", async () => {
    const { status } = setup("?deadhand=panic,duress,inactivity");
    expect(await status()).toMatchObject({
      available: true,
      panicShortcut: PREVIEW_PANIC_SHORTCUT,
      duressSet: true,
      inactivityDays: 30,
    });
  });

  it("keeps every trigger off, and unavailable, on a device without an app password", async () => {
    const { status } = setup("?deadhand=panic,duress,inactivity", "none");
    expect(await status()).toMatchObject({
      available: false,
      panicShortcut: null,
      duressSet: false,
      inactivityDays: null,
      lastUnlockedAtMs: null,
    });
  });

  it("says whether this device holds the recovery words", async () => {
    expect((await setup().status()).recoveryWordsAvailable).toBe(true);
    expect((await setup("?words=none").status()).recoveryWordsAvailable).toBe(false);
  });
});

describe("turning a trigger on", () => {
  it("needs the recovery proof, and refuses without one", async () => {
    const { refusal, status } = setup();
    expect(
      (await refusal("deadhand_set_panic", { ...PASSWORD, shortcut: "Control+Alt+KeyP", proof: null })).code,
    ).toBe("deadhand_recovery_proof_required");
    expect((await status()).panicShortcut).toBeNull();
  });

  it("takes three right words at distinct positions, in any case", async () => {
    const { call, deadhandEvents } = setup();
    const proof = words([1, 4, 9]);
    proof.words = proof.words.map((word) => String(word).toUpperCase());
    const armed = await call("deadhand_set_panic", {
      ...PASSWORD,
      shortcut: "Control+Alt+KeyP",
      proof,
    });
    expect(armed.panicShortcut).toBe("Control+Alt+KeyP");
    expect(deadhandEvents()).toHaveLength(1);
    expect(parseDeadhandStatus(deadhandEvents()[0]?.payload)).toEqual(armed);
  });

  it("refuses wrong words, repeated positions, and words this device does not hold", async () => {
    const { refusal } = setup();
    const wrong = { kind: "words", positions: [1, 4, 9], words: ["able", "able", "able"] };
    expect(
      (await refusal("deadhand_set_duress", { ...PASSWORD, duressPassword: "second", proof: wrong })).code,
    ).toBe("deadhand_recovery_words_wrong");
    const repeated = { kind: "words", positions: [1, 1, 9], words: ["ability", "ability", "abuse"] };
    expect(
      (await refusal("deadhand_set_duress", { ...PASSWORD, duressPassword: "second", proof: repeated })).code,
    ).toBe("deadhand_recovery_words_wrong");
    const none = setup("?words=none");
    expect(
      (
        await none.refusal("deadhand_set_duress", {
          ...PASSWORD,
          duressPassword: "second",
          proof: words([1, 4, 9]),
        })
      ).code,
    ).toBe("deadhand_recovery_words_unavailable");
  });

  it("takes another device as the proof only where the account has one", async () => {
    const { call } = setup();
    expect(
      (await call("deadhand_set_inactivity", { ...PASSWORD, days: 7, proof: DEVICE }))
        .inactivityDays,
    ).toBe(7);
    const alone = setup("?otherDevice=none");
    expect(
      (await alone.refusal("deadhand_set_inactivity", { ...PASSWORD, days: 7, proof: DEVICE })).code,
    ).toBe("deadhand_no_other_device");
  });

  it("asks for no proof to change or turn off a trigger that is on", async () => {
    const { call } = setup("?deadhand=panic");
    const changed = await call("deadhand_set_panic", {
      ...PASSWORD,
      shortcut: "Control+Alt+KeyO",
      proof: null,
    });
    expect(changed.panicShortcut).toBe("Control+Alt+KeyO");
    const off = await call("deadhand_set_panic", { ...PASSWORD, shortcut: null, proof: null });
    expect(off.panicShortcut).toBeNull();
  });

  it("counts a change as an unlock for the inactivity timer, and dates the wipe from it", async () => {
    const { call, advance, clock } = setup();
    advance(5_000);
    const armed = await call("deadhand_set_inactivity", {
      ...PASSWORD,
      days: 14,
      proof: DEVICE,
    });
    expect(armed).toMatchObject({
      inactivityDays: 14,
      lastUnlockedAtMs: clock(),
      wipeDueAtMs: clock() + 14 * DAY_MS,
    });
  });
});

describe("the checks every change makes", () => {
  it("needs the app password, and backs the next entry off after a wrong one", async () => {
    const { refusal, clock, call } = setup("?deadhand=panic");
    const wrong = await refusal("deadhand_set_panic", { password: "nope", shortcut: null, proof: null });
    expect(wrong).toEqual({ code: "app_password_wrong", retryAtMs: clock() + 250 });
    expect(
      (await refusal("deadhand_set_panic", { ...PASSWORD, shortcut: null, proof: null })).code,
    ).toBe("app_password_throttled");
    expect((await call("deadhand_status")).panicShortcut).toBe(PREVIEW_PANIC_SHORTCUT);
  });

  it("refuses while the app is locked", async () => {
    const { refusal } = setup("", "locked");
    expect(
      (await refusal("deadhand_set_inactivity", { ...PASSWORD, days: 7, proof: DEVICE })).code,
    ).toBe("app_locked");
  });

  it("refuses the app password as duress, a bare key and a period not offered", async () => {
    const { refusal } = setup();
    expect(
      (
        await refusal("deadhand_set_duress", {
          ...PASSWORD,
          duressPassword: PREVIEW_APP_PASSWORD,
          proof: DEVICE,
        })
      ).code,
    ).toBe("deadhand_duress_same_as_password");
    expect(
      (await refusal("deadhand_set_panic", { ...PASSWORD, shortcut: "KeyP", proof: DEVICE })).code,
    ).toBe("deadhand_shortcut_invalid");
    expect(
      (await refusal("deadhand_set_inactivity", { ...PASSWORD, days: 5, proof: DEVICE })).code,
    ).toBe("deadhand_period_invalid");
  });
});

describe("the panic prompt", () => {
  it("wipes with the app password, locked or not, and never answers", async () => {
    for (const lock of ["set", "locked", "sealed"] as const) {
      const { backend, wipes, status } = setup("?deadhand=panic", lock);
      expect((await status()).panicShortcut).toBe(PREVIEW_PANIC_SHORTCUT);
      let settled = false;
      void backend.invoke("deadhand_panic", PASSWORD).then(
        () => (settled = true),
        () => (settled = true),
      );
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(settled).toBe(false);
      expect(wipes).toHaveBeenCalledTimes(1);
      expect(backend.wiped()).toBe(true);
    }
  });

  it("wipes with the duress password too, and cannot tell the two apart", async () => {
    const { backend, wipes } = setup("?deadhand=panic,duress");
    void backend.invoke("deadhand_panic", { password: PREVIEW_DURESS_PASSWORD });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(wipes).toHaveBeenCalledTimes(1);
  });

  it("wipes nothing with a wrong password: it refuses and backs off, as an unlock does", async () => {
    const { refusal, wipes, clock } = setup("?deadhand=panic");
    expect(await refusal("deadhand_panic", { password: "nope" })).toEqual({
      code: "app_password_wrong",
      retryAtMs: clock() + 250,
    });
    expect(wipes).not.toHaveBeenCalled();
  });

  it("refuses while the panic trigger is off, and while a wipe runs", async () => {
    const { refusal, backend } = setup();
    expect((await refusal("deadhand_panic", PASSWORD)).code).toBe("deadhand_panic_off");
    const armed = setup("?deadhand=panic");
    void armed.backend.invoke("deadhand_panic", PASSWORD);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect((await armed.refusal("deadhand_panic", PASSWORD)).code).toBe("deadhand_wiping");
    expect(backend.wiped()).toBe(false);
  });
});

describe("the duress password at the unlock prompt", () => {
  it("wipes instead of unlocking, and the right password still unlocks", async () => {
    const wiped = setup("?deadhand=duress", "sealed");
    void wiped.backend.invoke("app_unlock", { password: PREVIEW_DURESS_PASSWORD });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(wiped.wipes).toHaveBeenCalledTimes(1);

    const opened = setup("?deadhand=duress", "sealed");
    const status = (await opened.backend.invoke("app_unlock", PASSWORD)) as { locked: boolean };
    expect(status.locked).toBe(false);
    expect(opened.wipes).not.toHaveBeenCalled();
  });

  it("is refused like any wrong password when it is not the duress password", async () => {
    const { refusal } = setup("?deadhand=duress", "locked");
    expect((await refusal("app_unlock", { password: "nope" })).code).toBe("app_password_wrong");
  });
});

describe("the app password under the triggers", () => {
  it("turns every trigger off when it is removed, and announces it", async () => {
    const { backend, status, deadhandEvents } = setup("?deadhand=panic,duress,inactivity");
    await backend.invoke("app_password_remove", { currentPassword: PREVIEW_APP_PASSWORD });
    expect(await status()).toMatchObject({
      available: false,
      panicShortcut: null,
      duressSet: false,
      inactivityDays: null,
    });
    expect(deadhandEvents()).toHaveLength(1);
  });

  it("makes the triggers available when a password is set", async () => {
    const { backend, status } = setup("", "none");
    expect((await status()).available).toBe(false);
    await backend.invoke("app_password_set", { currentPassword: null, newPassword: "correct horse" });
    expect((await status()).available).toBe(true);
  });

  it("announces every change with a newer seq", async () => {
    const { call, deadhandEvents } = setup();
    await call("deadhand_set_panic", { ...PASSWORD, shortcut: "Control+Alt+KeyP", proof: words([0, 1, 2]) });
    await call("deadhand_set_inactivity", { ...PASSWORD, days: 3, proof: DEVICE });
    const seqs = deadhandEvents().map((entry) => parseDeadhandStatus(entry.payload).seq);
    expect(seqs).toEqual([1, 2]);
  });
});

describe("the system", () => {
  it("keeps the handler the page registers, and a press reaches it", async () => {
    const { backend } = setup();
    const received: unknown[] = [];
    await backend.invoke("plugin:global-shortcut|register", {
      shortcuts: ["Control+Alt+KeyP"],
      handler: { onmessage: (event: unknown) => received.push(event) },
    });
    expect(backend.registered()).toEqual(["Control+Alt+KeyP"]);
    expect(backend.press("Control+Alt+KeyP")).toBe(true);
    expect(received).toEqual([{ shortcut: "Control+Alt+KeyP", id: 1, state: "Pressed" }]);
    await backend.invoke("plugin:global-shortcut|unregister", { shortcuts: ["Control+Alt+KeyP"] });
    expect(backend.press("Control+Alt+KeyP")).toBe(false);
  });

  it("refuses every registration when another app holds the key", async () => {
    const { backend } = setup("?shortcut=busy");
    await expect(
      backend.invoke("plugin:global-shortcut|register", {
        shortcuts: ["Control+Alt+KeyP"],
        handler: { onmessage: () => undefined },
      }),
    ).rejects.toBeDefined();
    expect(backend.registered()).toEqual([]);
  });

  it("counts how often the window was asked to come back", async () => {
    const { backend } = setup();
    await backend.invoke("summon_main_window", {});
    await backend.invoke("summon_main_window", {});
    expect(backend.summons()).toBe(2);
  });
});
