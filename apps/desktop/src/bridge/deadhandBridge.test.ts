import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { register, unregister, type ShortcutEvent } from "@tauri-apps/plugin-global-shortcut";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEADHAND_CHANGED_EVENT,
  followDeadhand,
  getDeadhandStatus,
  isPanicShortcut,
  listenForDeadhand,
  panicWipe,
  registerPanicShortcut,
  setDuressPassword,
  setInactivityTimer,
  setPanicShortcut,
  unregisterPanicShortcut,
  type DeadhandRecoveryProof,
} from "./deadhandBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-global-shortcut", () => ({
  register: vi.fn(),
  unregister: vi.fn(),
}));

const DAY_MS = 24 * 60 * 60 * 1_000;
const WORDS: DeadhandRecoveryProof = {
  kind: "words",
  positions: [2, 6, 11],
  words: ["abandon", "ability", "about"],
};

function status(overrides: Record<string, unknown> = {}) {
  return {
    available: true,
    panicShortcut: null,
    duressSet: false,
    inactivityDays: null,
    lastUnlockedAtMs: null,
    wipeDueAtMs: null,
    recoveryWordsAvailable: true,
    seq: 1,
    ...overrides,
  };
}

const TIMER = {
  inactivityDays: 7,
  lastUnlockedAtMs: 1_800_000_000_000,
  wipeDueAtMs: 1_800_000_000_000 + 7 * DAY_MS,
};

type EventHandler = (event: { payload: unknown }) => void;

function lastHandler(): EventHandler {
  const calls = vi.mocked(listen).mock.calls as unknown as [string, EventHandler][];
  const [event, handler] = calls[calls.length - 1];
  expect(event).toBe(DEADHAND_CHANGED_EVENT);
  return handler;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  vi.mocked(register).mockReset();
  vi.mocked(unregister).mockReset();
});

describe("the deadhand status", () => {
  it("reads every trigger off, and every trigger on", async () => {
    vi.mocked(invoke).mockResolvedValue(status({ available: false }));
    await expect(getDeadhandStatus()).resolves.toEqual(status({ available: false }));
    expect(invoke).toHaveBeenCalledWith("deadhand_status");

    const armed = status({ panicShortcut: "Control+Alt+KeyP", duressSet: true, ...TIMER });
    vi.mocked(invoke).mockResolvedValue(armed);
    await expect(getDeadhandStatus()).resolves.toEqual(armed);
  });

  it.each([
    ["a missing field", { available: true, panicShortcut: null, duressSet: false, seq: 1 }],
    ["an extra field", status({ extra: true })],
    ["a trigger on without a password", status({ available: false, duressSet: true })],
    ["a bare key for a shortcut", status({ panicShortcut: "KeyP" })],
    ["a period that is not offered", status({ ...TIMER, inactivityDays: 5 })],
    ["a timer without its last unlock", status({ ...TIMER, lastUnlockedAtMs: null })],
    ["a due time that does not follow", status({ ...TIMER, wipeDueAtMs: TIMER.wipeDueAtMs + 1 })],
    ["a last unlock while the timer is off", status({ lastUnlockedAtMs: 1 })],
    ["a fractional seq", status({ seq: 1.5 })],
  ])("refuses a status with %s", async (_label, value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(getDeadhandStatus()).rejects.toThrow();
  });
});

describe("the deadhand commands", () => {
  it("send the password, the setting and the proof under the command's own names", async () => {
    vi.mocked(invoke).mockResolvedValue(status({ panicShortcut: "Control+Alt+KeyP" }));
    await setPanicShortcut("app", "Control+Alt+KeyP", WORDS);
    expect(invoke).toHaveBeenLastCalledWith("deadhand_set_panic", {
      password: "app",
      shortcut: "Control+Alt+KeyP",
      proof: WORDS,
    });

    vi.mocked(invoke).mockResolvedValue(status({ duressSet: true }));
    await setDuressPassword("app", "duress", { kind: "otherDevice" });
    expect(invoke).toHaveBeenLastCalledWith("deadhand_set_duress", {
      password: "app",
      duressPassword: "duress",
      proof: { kind: "otherDevice" },
    });

    vi.mocked(invoke).mockResolvedValue(status(TIMER));
    await expect(setInactivityTimer("app", 7, WORDS)).resolves.toEqual(status(TIMER));
    expect(invoke).toHaveBeenLastCalledWith("deadhand_set_inactivity", {
      password: "app",
      days: 7,
      proof: WORDS,
    });

    // Changing or turning off an armed trigger carries no proof.
    vi.mocked(invoke).mockResolvedValue(status());
    await setPanicShortcut("app", null, null);
    expect(invoke).toHaveBeenLastCalledWith("deadhand_set_panic", {
      password: "app",
      shortcut: null,
      proof: null,
    });
    await setDuressPassword("app", null, null);
    await setInactivityTimer("app", null, null);
    expect(invoke).toHaveBeenLastCalledWith("deadhand_set_inactivity", {
      password: "app",
      days: null,
      proof: null,
    });
  });

  it("refuse a shortcut, a period or a proof the backend would refuse, before sending", async () => {
    await expect(setPanicShortcut("app", "Control+Control+KeyP", null)).rejects.toThrow();
    await expect(
      setInactivityTimer("app", 10 as unknown as 7, { kind: "otherDevice" }),
    ).rejects.toThrow();
    const repeated: DeadhandRecoveryProof = {
      kind: "words",
      positions: [2, 2, 11],
      words: ["a", "b", "c"],
    };
    await expect(setDuressPassword("app", "duress", repeated)).rejects.toThrow();
    const blank: DeadhandRecoveryProof = {
      kind: "words",
      positions: [0, 1, 24],
      words: ["a", "b", "c"],
    };
    await expect(setDuressPassword("app", "duress", blank)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("wipe with the panic prompt's password and never settle, or reject a wrong one", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(undefined);
    let settled = false;
    void panicWipe("app").then(
      () => (settled = true),
      () => (settled = true),
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(settled).toBe(false);
    expect(invoke).toHaveBeenLastCalledWith("deadhand_panic", { password: "app" });

    vi.mocked(invoke).mockRejectedValueOnce({ code: "app_password_wrong", retryAtMs: 1_250 });
    await expect(panicWipe("wrong")).rejects.toEqual({
      code: "app_password_wrong",
      retryAtMs: 1_250,
    });
  });
});

describe("the panic shortcut", () => {
  it.each(["Control+Alt+KeyP", "Super+F12", "Control+Shift+Digit0", "Alt+Space"])(
    "takes %s",
    (value) => expect(isPanicShortcut(value)).toBe(true),
  );

  it.each(["", "KeyP", "Control+", "+KeyP", "Control+Alt", "Hyper+KeyP", "Control+Key P", 7])(
    "refuses %s",
    (value) => expect(isPanicShortcut(value)).toBe(false),
  );

  it("registers system-wide and hands on presses only", async () => {
    vi.mocked(unregister).mockResolvedValue(undefined);
    vi.mocked(register).mockResolvedValue(undefined);
    const onPressed = vi.fn();
    await registerPanicShortcut("Control+Alt+KeyP", onPressed);
    const [accelerator, handler] = vi.mocked(register).mock.calls[0] as unknown as [
      string,
      (event: ShortcutEvent) => void,
    ];
    expect(accelerator).toBe("Control+Alt+KeyP");
    handler({ shortcut: accelerator, id: 1, state: "Pressed" });
    handler({ shortcut: accelerator, id: 1, state: "Released" });
    expect(onPressed).toHaveBeenCalledTimes(1);

    await unregisterPanicShortcut("Control+Alt+KeyP");
    expect(unregister).toHaveBeenLastCalledWith("Control+Alt+KeyP");
    await expect(registerPanicShortcut("KeyP", onPressed)).rejects.toThrow();
  });
});

describe("the deadhand event", () => {
  it("hands on well-formed events and drops malformed ones", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onStatus = vi.fn();
    await expect(listenForDeadhand(onStatus)).resolves.toBe(unlisten);
    const handler = lastHandler();
    handler({ payload: status({ duressSet: true, seq: 2 }) });
    handler({ payload: status({ duressSet: "yes" }) });
    handler({ payload: null });
    expect(onStatus.mock.calls).toEqual([[status({ duressSet: true, seq: 2 })]]);
  });

  it("is followed from the first read on, and a late read never undoes a newer event", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    let answer: (value: unknown) => void = () => undefined;
    vi.mocked(invoke).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const onStatus = vi.fn();
    const stop = followDeadhand(onStatus);
    await Promise.resolve();
    const handler = lastHandler();

    handler({ payload: status({ duressSet: true, seq: 3 }) });
    answer(status({ seq: 2 }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(onStatus.mock.calls).toEqual([[status({ duressSet: true, seq: 3 })]]);

    handler({ payload: status({ seq: 4 }) });
    stop();
    handler({ payload: status({ duressSet: true, seq: 5 }) });
    expect(onStatus.mock.calls).toEqual([
      [status({ duressSet: true, seq: 3 })],
      [status({ seq: 4 })],
    ]);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
