import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import {
  createDeadhandFlow,
  requestMode,
  type DeadhandFlowDeps,
  type DeadhandSubmission,
} from "./deadhandFlow";

const DAY_MS = 24 * 60 * 60 * 1_000;

const OFF: DeadhandStatus = {
  available: true,
  panicShortcut: null,
  duressSet: false,
  inactivityDays: null,
  lastUnlockedAtMs: null,
  wipeDueAtMs: null,
  recoveryWordsAvailable: true,
  seq: 1,
};

const PANIC_ON: DeadhandStatus = { ...OFF, panicShortcut: "Control+Alt+KeyP", seq: 2 };
const DURESS_ON: DeadhandStatus = { ...OFF, duressSet: true, seq: 2 };
const TIMER_ON: DeadhandStatus = {
  ...OFF,
  inactivityDays: 7,
  lastUnlockedAtMs: 1_000,
  wipeDueAtMs: 1_000 + 7 * DAY_MS,
  seq: 2,
};

const UNLOCKED: AppLockStatus = {
  passwordSet: true,
  locked: false,
  keysSealed: false,
  retryAtMs: null,
  seq: 1,
};

const WORDS = {
  kind: "words",
  positions: [1, 4, 9],
  words: ["ability", "above", "abuse"],
} as const;

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

interface Setup {
  deadhand: DeadhandStatus | null;
  lock: AppLockStatus | null;
  /** Runs when the confirm is accepted, before its action: the state the person left behind changes. */
  whileDeciding?: () => void;
  /** The person declines the question. */
  decline?: boolean;
}

function setup(start: Partial<Setup> = {}, overrides: Partial<DeadhandFlowDeps> = {}) {
  const state: Setup = { deadhand: OFF, lock: UNLOCKED, ...start };
  const confirms: ConfirmRequest<unknown>[] = [];
  const confirm = (async (request: ConfirmRequest<unknown>): Promise<ConfirmResult<unknown>> => {
    confirms.push(request);
    if (request.target !== undefined && !request.target.isCurrent()) return { status: "invalidated" };
    if (state.decline === true) return { status: "cancelled" };
    state.whileDeciding?.();
    const result = await request.action?.(new AbortController().signal);
    if (result === undefined || result.ok) return { status: "confirmed", value: result?.value };
    // A refusal keeps the dialog open; the person leaves it afterwards.
    return { status: "cancelled" };
  }) as DeadhandFlowDeps["confirm"];
  const deps: DeadhandFlowDeps = {
    status: () => state.deadhand,
    lockStatus: () => state.lock,
    setPanic: vi.fn(async (_password, shortcut) => ({ ...OFF, panicShortcut: shortcut, seq: 9 })),
    setDuress: vi.fn(async (_password, duress) => ({ ...OFF, duressSet: duress !== null, seq: 9 })),
    setInactivity: vi.fn(async (_password, days) => ({
      ...OFF,
      inactivityDays: days,
      lastUnlockedAtMs: days === null ? null : 5_000,
      wipeDueAtMs: days === null ? null : 5_000 + days * DAY_MS,
      seq: 9,
    })),
    applyStatus: vi.fn(),
    refreshStatus: vi.fn(),
    refreshLockStatus: vi.fn(),
    probeShortcut: vi.fn(async () => true),
    voiceAccelerator: () => null,
    confirm,
    text: () => enCatalog.deadhand,
    lockText: () => enCatalog.lock,
    now: () => 10_000,
    ...overrides,
  };
  return { flow: createDeadhandFlow(deps), deps, state, confirms };
}

function panicOn(overrides: Partial<DeadhandSubmission> = {}): DeadhandSubmission {
  return {
    request: { trigger: "panic", shortcut: "Control+Alt+KeyP" },
    password: "hub-preview",
    proof: WORDS,
    ...overrides,
  };
}

describe("what a submission does to its trigger", () => {
  it("turns it on when it was off, changes it when it is on, and turns it off with null", () => {
    expect(requestMode(OFF, { trigger: "panic", shortcut: "Control+Alt+KeyP" })).toBe("on");
    expect(requestMode(PANIC_ON, { trigger: "panic", shortcut: "Control+Alt+KeyO" })).toBe("change");
    expect(requestMode(PANIC_ON, { trigger: "panic", shortcut: null })).toBe("off");
    expect(requestMode(OFF, { trigger: "duress", duress: "x", repeat: "x" })).toBe("on");
    expect(requestMode(DURESS_ON, { trigger: "duress", duress: null, repeat: "" })).toBe("off");
    expect(requestMode(TIMER_ON, { trigger: "inactivity", days: 30 })).toBe("change");
    expect(requestMode(OFF, { trigger: "inactivity", days: 3 })).toBe("on");
  });
});

describe("turning a trigger on", () => {
  it("asks first, in plain words about what is lost, then sends password, value and proof", async () => {
    const { flow, deps, confirms } = setup();
    const result = await flow.submit(panicOn());
    expect(result).toEqual({ kind: "done", mode: "on" });
    expect(confirms).toHaveLength(1);
    expect(confirms[0]).toMatchObject({
      title: "Turn on the panic shortcut?",
      confirmLabel: "Turn on",
      tone: "danger",
    });
    expect(confirms[0]?.description).toContain("deletes Yappers data on this device");
    expect(confirms[0]?.description).toContain("can't be undone");
    expect(confirms[0]?.description).toContain("shortcut plus your app password");
    expect(deps.setPanic).toHaveBeenCalledWith("hub-preview", "Control+Alt+KeyP", WORDS);
    expect(deps.applyStatus).toHaveBeenCalledWith(
      expect.objectContaining({ panicShortcut: "Control+Alt+KeyP" }),
    );
  });

  it("sends nothing when the person declines the question", async () => {
    const { flow, deps } = setup({ decline: true });
    expect(await flow.submit(panicOn())).toEqual({ kind: "cancelled" });
    expect(deps.setPanic).not.toHaveBeenCalled();
    expect(deps.applyStatus).not.toHaveBeenCalled();
  });

  it("carries another device as the proof when the person chose it", async () => {
    const { flow, deps } = setup();
    await flow.submit(panicOn({ proof: { kind: "otherDevice" } }));
    expect(deps.setPanic).toHaveBeenCalledWith("hub-preview", "Control+Alt+KeyP", { kind: "otherDevice" });
  });

  it.each([
    ["no proof at all", { proof: null }],
    ["a blank word", { proof: { kind: "words", positions: [1, 4, 9], words: ["ability", " ", "abuse"] } }],
  ] as const)("does not go on with %s, and asks nothing", async (_label, patch) => {
    const { flow, deps, confirms } = setup();
    expect(await flow.submit(panicOn(patch as Partial<DeadhandSubmission>))).toEqual({
      kind: "invalid",
      problem: "proof_incomplete",
    });
    expect(confirms).toHaveLength(0);
    expect(deps.setPanic).not.toHaveBeenCalled();
  });

  it("checks the app password before it asks: empty and over-long have their own lines", async () => {
    const { flow, deps, confirms } = setup();
    expect(await flow.submit(panicOn({ password: "" }))).toEqual({
      kind: "invalid",
      problem: "password_empty",
    });
    expect(await flow.submit(panicOn({ password: "x".repeat(1_025) }))).toEqual({
      kind: "invalid",
      problem: "password_too_long",
    });
    expect(confirms).toHaveLength(0);
    expect(deps.setPanic).not.toHaveBeenCalled();
  });

  it("shows a refusal of the backend in the open question, and answers it as refused", async () => {
    const setPanic = vi.fn(async () => {
      throw { code: "deadhand_recovery_words_wrong" };
    });
    const { flow, deps, confirms } = setup({}, { setPanic });
    const result = await flow.submit(panicOn());
    expect(result).toEqual({
      kind: "refused",
      refusal: { code: "deadhand_recovery_words_wrong", retryAtMs: null },
    });
    expect(deps.applyStatus).not.toHaveBeenCalled();
    // The question's own action reports the refusal in words.
    const shown = await confirms[0]?.action?.(new AbortController().signal);
    expect(shown).toEqual({
      ok: false,
      message: enCatalog.deadhand.refusal("deadhand_recovery_words_wrong"),
    });
  });

  it("names the wait a wrong password started", async () => {
    const setPanic = vi.fn(async () => {
      throw { code: "app_password_wrong", retryAtMs: 10_000 + 4_000 };
    });
    const { flow, confirms } = setup({}, { setPanic });
    expect(await flow.submit(panicOn())).toMatchObject({
      kind: "refused",
      refusal: { code: "app_password_wrong" },
    });
    const shown = await confirms[0]?.action?.(new AbortController().signal);
    expect(shown).toEqual({ ok: false, message: "That password is not right. Try again in 4 seconds." });
  });
});

describe("the panic shortcut", () => {
  it("refuses a shortcut Yappers cannot take before anything changes, and asks nothing", async () => {
    const probeShortcut = vi.fn(async () => false);
    const { flow, deps, confirms } = setup({}, { probeShortcut });
    expect(await flow.submit(panicOn())).toEqual({ kind: "invalid", problem: "shortcut_unavailable" });
    expect(probeShortcut).toHaveBeenCalledWith("Control+Alt+KeyP");
    expect(confirms).toHaveLength(0);
    expect(deps.setPanic).not.toHaveBeenCalled();
  });

  it("refuses the key push-to-talk holds system-wide, without taking it", async () => {
    const { flow, deps } = setup({}, { voiceAccelerator: () => "Control+Alt+KeyP" });
    expect(await flow.submit(panicOn())).toEqual({ kind: "invalid", problem: "shortcut_voice" });
    expect(deps.probeShortcut).not.toHaveBeenCalled();
  });

  it("refuses a missing or invalid shortcut, and one that is the shortcut already", async () => {
    const { flow } = setup();
    expect(await flow.submit(panicOn({ request: { trigger: "panic", shortcut: "KeyP" } }))).toEqual({
      kind: "invalid",
      problem: "shortcut_missing",
    });
    const armed = setup({ deadhand: PANIC_ON });
    expect(
      await armed.flow.submit(panicOn({ request: { trigger: "panic", shortcut: "Control+Alt+KeyP" } })),
    ).toEqual({ kind: "invalid", problem: "shortcut_unchanged" });
  });

  it("changes the shortcut without asking and without a proof", async () => {
    const { flow, deps, confirms } = setup({ deadhand: PANIC_ON });
    const result = await flow.submit(
      panicOn({ request: { trigger: "panic", shortcut: "Control+Alt+KeyO" }, proof: null }),
    );
    expect(result).toEqual({ kind: "done", mode: "change" });
    expect(confirms).toHaveLength(0);
    expect(deps.setPanic).toHaveBeenCalledWith("hub-preview", "Control+Alt+KeyO", null);
  });

  it("turns it off after a neutral question, sending null and no proof", async () => {
    const { flow, deps, confirms } = setup({ deadhand: PANIC_ON });
    const result = await flow.submit(panicOn({ request: { trigger: "panic", shortcut: null } }));
    expect(result).toEqual({ kind: "done", mode: "off" });
    expect(confirms[0]).toMatchObject({
      title: "Turn off the panic shortcut?",
      confirmLabel: "Turn off",
      tone: "neutral",
    });
    expect(deps.setPanic).toHaveBeenCalledWith("hub-preview", null, null);
    expect(deps.probeShortcut).not.toHaveBeenCalled();
  });
});

describe("the duress password", () => {
  const duress = (password: string, repeat: string): DeadhandSubmission => ({
    request: { trigger: "duress", duress: password, repeat },
    password: "hub-preview",
    proof: WORDS,
  });

  it("wants it twice, and non-empty, within the limit", async () => {
    const { flow, deps } = setup();
    expect(await flow.submit(duress("one", "two"))).toEqual({
      kind: "invalid",
      problem: "duress_mismatch",
    });
    expect(await flow.submit(duress("", ""))).toEqual({ kind: "invalid", problem: "duress_empty" });
    expect(await flow.submit(duress("x".repeat(1_025), "x".repeat(1_025)))).toEqual({
      kind: "invalid",
      problem: "duress_too_long",
    });
    expect(deps.setDuress).not.toHaveBeenCalled();
  });

  it("turns on with the duress password, the app password and the proof", async () => {
    const { flow, deps, confirms } = setup();
    expect(await flow.submit(duress("second", "second"))).toEqual({ kind: "done", mode: "on" });
    expect(confirms[0]).toMatchObject({ title: "Turn on the duress password?", tone: "danger" });
    expect(confirms[0]?.description).toContain("silently deletes Yappers data on this device");
    expect(deps.setDuress).toHaveBeenCalledWith("hub-preview", "second", WORDS);
  });

  it("shows the backend's refusal of the app password as the duress password", async () => {
    const setDuress = vi.fn(async () => {
      throw { code: "deadhand_duress_same_as_password" };
    });
    const { flow, confirms } = setup({}, { setDuress });
    expect(await flow.submit(duress("hub-preview", "hub-preview"))).toMatchObject({ kind: "refused" });
    const shown = await confirms[0]?.action?.(new AbortController().signal);
    expect(shown).toEqual({
      ok: false,
      message: "That is your app password. Choose a different duress password.",
    });
  });

  it("removes it after a question that says a typed duress password then counts as wrong", async () => {
    const { flow, deps, confirms } = setup({ deadhand: DURESS_ON });
    const result = await flow.submit({
      request: { trigger: "duress", duress: null, repeat: "" },
      password: "hub-preview",
      proof: null,
    });
    expect(result).toEqual({ kind: "done", mode: "off" });
    expect(confirms[0]?.description).toContain("count as a wrong password");
    expect(deps.setDuress).toHaveBeenCalledWith("hub-preview", null, null);
  });
});

describe("the inactivity wipe", () => {
  it("turns on for a period after a question that names what is lost", async () => {
    const { flow, deps, confirms } = setup();
    const result = await flow.submit({
      request: { trigger: "inactivity", days: 14 },
      password: "hub-preview",
      proof: WORDS,
    });
    expect(result).toEqual({ kind: "done", mode: "on" });
    expect(confirms[0]?.description).toContain("deleted if it isn't unlocked in time");
    expect(deps.setInactivity).toHaveBeenCalledWith("hub-preview", 14, WORDS);
  });

  it("changes the period without asking, and refuses the period it has", async () => {
    const { flow, deps, confirms } = setup({ deadhand: TIMER_ON });
    expect(
      await flow.submit({ request: { trigger: "inactivity", days: 7 }, password: "hub-preview", proof: null }),
    ).toEqual({ kind: "invalid", problem: "period_unchanged" });
    expect(
      await flow.submit({ request: { trigger: "inactivity", days: 90 }, password: "hub-preview", proof: null }),
    ).toEqual({ kind: "done", mode: "change" });
    expect(confirms).toHaveLength(0);
    expect(deps.setInactivity).toHaveBeenCalledTimes(1);
    expect(deps.setInactivity).toHaveBeenCalledWith("hub-preview", 90, null);
  });

  it("turns off after a question", async () => {
    const { flow, deps, confirms } = setup({ deadhand: TIMER_ON });
    const result = await flow.submit({
      request: { trigger: "inactivity", days: null },
      password: "hub-preview",
      proof: null,
    });
    expect(result).toEqual({ kind: "done", mode: "off" });
    expect(confirms[0]?.title).toBe("Turn off the inactivity wipe?");
    expect(deps.setInactivity).toHaveBeenCalledWith("hub-preview", null, null);
  });
});

describe("a state that is not what the form needs", () => {
  it("does nothing before the deadhand is known, or without an app password", async () => {
    for (const deadhand of [null, { ...OFF, available: false }]) {
      const { flow, deps, confirms } = setup({ deadhand });
      expect(await flow.submit(panicOn())).toEqual({ kind: "invalid", problem: "stale" });
      expect(confirms).toHaveLength(0);
      expect(deps.setPanic).not.toHaveBeenCalled();
    }
  });

  it("says the app is locked, and sends nothing, while it is", async () => {
    const { flow, deps } = setup({ lock: { ...UNLOCKED, locked: true } });
    expect(await flow.submit(panicOn())).toEqual({ kind: "invalid", problem: "locked" });
    expect(deps.setPanic).not.toHaveBeenCalled();
  });

  it("has nothing to turn off when the trigger is off already", async () => {
    const { flow, deps } = setup();
    expect(await flow.submit(panicOn({ request: { trigger: "panic", shortcut: null } }))).toEqual({
      kind: "invalid",
      problem: "stale",
    });
    expect(deps.setPanic).not.toHaveBeenCalled();
  });

  it("re-checks when the question is accepted: the lock or another window changed things", async () => {
    for (const change of [
      (state: Setup) => {
        state.lock = { ...UNLOCKED, locked: true };
      },
      (state: Setup) => {
        state.deadhand = { ...OFF, available: false };
      },
      (state: Setup) => {
        state.deadhand = PANIC_ON;
      },
    ]) {
      const ref: { state: Setup | null } = { state: null };
      const made = setup({ whileDeciding: () => ref.state && change(ref.state) });
      ref.state = made.state;
      const result = await made.flow.submit(panicOn());
      expect(result.kind === "invalid" || result.kind === "cancelled").toBe(true);
      expect(made.deps.setPanic).not.toHaveBeenCalled();
    }
  });

  it("drops a question whose target changed before it was even shown", async () => {
    const ref: { state: Setup | null } = { state: null };
    const made = setup(
      {},
      {
        probeShortcut: vi.fn(async () => {
          // Another window turned the trigger on while Hub checked the key.
          if (ref.state !== null) ref.state.deadhand = PANIC_ON;
          return true;
        }),
      },
    );
    ref.state = made.state;
    expect(await made.flow.submit(panicOn())).toEqual({ kind: "invalid", problem: "stale" });
    expect(made.confirms).toHaveLength(0);
  });

  it("reads both statuses again when a refusal says the lock is not what the UI holds", async () => {
    const setPanic = vi.fn(async () => {
      throw { code: "app_locked" };
    });
    const { flow, deps } = setup({ deadhand: PANIC_ON }, { setPanic });
    const result = await flow.submit(
      panicOn({ request: { trigger: "panic", shortcut: "Control+Alt+KeyO" } }),
    );
    expect(result).toMatchObject({ kind: "refused", refusal: { code: "app_locked" } });
    expect(deps.refreshLockStatus).toHaveBeenCalledTimes(1);
    expect(deps.refreshStatus).toHaveBeenCalledTimes(1);
  });

  it("leaves both statuses alone after a plain refusal", async () => {
    const setPanic = vi.fn(async () => {
      throw { code: "app_password_wrong", retryAtMs: 1 };
    });
    const { flow, deps } = setup({ deadhand: PANIC_ON }, { setPanic });
    await flow.submit(panicOn({ request: { trigger: "panic", shortcut: "Control+Alt+KeyO" } }));
    expect(deps.refreshLockStatus).not.toHaveBeenCalled();
    expect(deps.refreshStatus).not.toHaveBeenCalled();
  });
});

describe("one change at a time", () => {
  it("ignores a second submission while the first waits for the backend", async () => {
    const answer = deferred<DeadhandStatus>();
    const setPanic = vi.fn(() => answer.promise);
    const { flow } = setup({ deadhand: PANIC_ON }, { setPanic });
    const change = panicOn({ request: { trigger: "panic", shortcut: "Control+Alt+KeyO" }, proof: null });
    const first = flow.submit(change);
    expect(await flow.submit(change)).toEqual({ kind: "busy" });
    expect(setPanic).toHaveBeenCalledTimes(1);
    answer.resolve({ ...PANIC_ON, panicShortcut: "Control+Alt+KeyO", seq: 9 });
    expect(await first).toEqual({ kind: "done", mode: "change" });
    // Once it ended, the next one goes through.
    expect(await flow.submit(change)).toEqual({ kind: "done", mode: "change" });
  });

  it("ignores a second submission while the first waits for the person's answer", async () => {
    const decision = deferred<ConfirmResult<unknown>>();
    const confirm = vi.fn(() => decision.promise) as unknown as DeadhandFlowDeps["confirm"];
    const { flow, deps } = setup({}, { confirm });
    const first = flow.submit(panicOn());
    await Promise.resolve();
    await Promise.resolve();
    expect(await flow.submit(panicOn())).toEqual({ kind: "busy" });
    decision.resolve({ status: "cancelled" });
    expect(await first).toEqual({ kind: "cancelled" });
    expect(deps.setPanic).not.toHaveBeenCalled();
  });
});
