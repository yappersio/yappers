import { describe, expect, it } from "vitest";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  armedTriggers,
  buildProof,
  captureShortcut,
  isTriggerOn,
  panicNotice,
  pickProofPositions,
  PROOF_POSITION_POOL,
  refusalLine,
  shortcutKeys,
  triggersAvailable,
} from "./deadhandModel";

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

const DAY_MS = 24 * 60 * 60 * 1_000;

function key(code: string, held: Partial<Record<"ctrl" | "alt" | "shift" | "meta", boolean>> = {}) {
  return {
    code,
    ctrlKey: held.ctrl === true,
    altKey: held.alt === true,
    shiftKey: held.shift === true,
    metaKey: held.meta === true,
  };
}

describe("which triggers are on", () => {
  it("reads each trigger from the status, in display order", () => {
    expect(armedTriggers(null)).toEqual([]);
    expect(armedTriggers(OFF)).toEqual([]);
    expect(armedTriggers({ ...OFF, duressSet: true })).toEqual(["duress"]);
    expect(
      armedTriggers({
        ...OFF,
        panicShortcut: "Control+Alt+KeyP",
        duressSet: true,
        inactivityDays: 7,
        lastUnlockedAtMs: 1_000,
        wipeDueAtMs: 1_000 + 7 * DAY_MS,
      }),
    ).toEqual(["panic", "duress", "inactivity"]);
    expect(isTriggerOn({ ...OFF, panicShortcut: "Control+Alt+KeyP" }, "panic")).toBe(true);
    expect(isTriggerOn(OFF, "inactivity")).toBe(false);
  });

  it("offers the triggers only while an app password stands", () => {
    expect(triggersAvailable(null)).toBe(false);
    expect(triggersAvailable({ ...OFF, available: false })).toBe(false);
    expect(triggersAvailable(OFF)).toBe(true);
  });
});

describe("the three recovery words asked for", () => {
  it("draws three distinct positions of the first twelve, ascending", () => {
    for (let round = 0; round < 200; round += 1) {
      const positions = pickProofPositions();
      expect(new Set(positions).size).toBe(3);
      expect([...positions].sort((a, b) => a - b)).toEqual(positions);
      for (const position of positions) {
        expect(position).toBeGreaterThanOrEqual(0);
        expect(position).toBeLessThan(PROOF_POSITION_POOL);
      }
    }
  });

  it("follows the random source, and never runs off the pool at the top of its range", () => {
    expect(pickProofPositions(() => 0)).toEqual([0, 1, 2]);
    const top = pickProofPositions(() => 0.999999);
    expect(new Set(top).size).toBe(3);
    expect(Math.max(...top)).toBeLessThan(PROOF_POSITION_POOL);
    // Each position turns up: a fair draw is not stuck on a few.
    const seen = new Set<number>();
    for (let step = 0; step < 100; step += 1) {
      const draw = (step + 0.5) / 100;
      for (const position of pickProofPositions(() => draw)) seen.add(position);
    }
    expect(seen.size).toBe(PROOF_POSITION_POOL);
  });

  it("builds the proof the bridge takes, trimmed, and none while a word is missing", () => {
    expect(
      buildProof({ kind: "words", positions: [1, 4, 9], words: [" able ", "above", "abuse\n"] }),
    ).toEqual({ kind: "words", positions: [1, 4, 9], words: ["able", "above", "abuse"] });
    expect(buildProof({ kind: "words", positions: [1, 4, 9], words: ["able", " ", "abuse"] })).toBeNull();
    expect(buildProof({ kind: "words", positions: [1, 4, 9], words: ["", "", ""] })).toBeNull();
    expect(buildProof({ kind: "otherDevice" })).toEqual({ kind: "otherDevice" });
  });
});

describe("the shortcut a key press names", () => {
  it("takes a key held with Ctrl, Alt or Win, as the accelerator the plugin parses", () => {
    expect(captureShortcut(key("KeyP", { ctrl: true, alt: true }))).toEqual({
      ok: true,
      accelerator: "Control+Alt+KeyP",
    });
    expect(captureShortcut(key("F12", { meta: true }))).toEqual({ ok: true, accelerator: "Super+F12" });
    expect(captureShortcut(key("Digit0", { ctrl: true, shift: true }))).toEqual({
      ok: true,
      accelerator: "Control+Shift+Digit0",
    });
  });

  it("refuses a bare key and Shift alone: typing must never set it off", () => {
    expect(captureShortcut(key("KeyP"))).toEqual({ ok: false, problem: "no_modifier" });
    expect(captureShortcut(key("KeyP", { shift: true }))).toEqual({ ok: false, problem: "no_modifier" });
    expect(captureShortcut(key("F5"))).toEqual({ ok: false, problem: "no_modifier" });
  });

  it("refuses a modifier alone and a key with no usable code", () => {
    expect(captureShortcut(key("ControlLeft", { ctrl: true }))).toEqual({
      ok: false,
      problem: "not_a_key",
    });
    expect(captureShortcut(key("", { ctrl: true }))).toEqual({ ok: false, problem: "not_a_key" });
    expect(captureShortcut(key("Key P", { ctrl: true }))).toEqual({ ok: false, problem: "not_a_key" });
  });

  it("shows the accelerator as the keys a person reads", () => {
    const labels = enCatalog.voice;
    expect(shortcutKeys("Control+Alt+KeyP", labels)).toEqual(["Ctrl", "Alt", "P"]);
    expect(shortcutKeys("Super+F12", labels)).toEqual(["Win", "F12"]);
    expect(shortcutKeys("Control+Shift+Digit0", labels)).toEqual(["Ctrl", "Shift", "0"]);
  });
});

describe("what a refusal says", () => {
  const text = enCatalog.deadhand;
  const lock = enCatalog.lock;

  it("says the deadhand's own refusals in the deadhand's words", () => {
    expect(refusalLine(text, lock, { code: "deadhand_recovery_words_wrong", retryAtMs: null }, 0)).toBe(
      text.refusal("deadhand_recovery_words_wrong"),
    );
    expect(refusalLine(text, lock, { code: "deadhand_panic_off", retryAtMs: null }, 0)).toContain(
      "Nothing was wiped",
    );
  });

  it("says the app password's refusals in the lock's, a wrong one with the wait that is left", () => {
    expect(refusalLine(text, lock, { code: "app_password_wrong", retryAtMs: 1_000 + 12_000 }, 1_000)).toBe(
      "That password is not right. Try again in 12 seconds.",
    );
    expect(refusalLine(text, lock, { code: "app_locked", retryAtMs: null }, 0)).toBe(
      lock.refusal("app_locked"),
    );
    expect(refusalLine(text, lock, { code: "app_password_same_as_duress", retryAtMs: null }, 0)).toContain(
      "already used for something else",
    );
  });

  it("has a Turkish line for every refusal and problem the English one has", () => {
    const codes = [
      "deadhand_recovery_proof_required",
      "deadhand_recovery_words_wrong",
      "deadhand_recovery_words_unavailable",
      "deadhand_no_other_device",
      "deadhand_duress_same_as_password",
      "deadhand_shortcut_invalid",
      "deadhand_period_invalid",
      "deadhand_panic_off",
      "deadhand_wiping",
      "deadhand_failed",
      "deadhand_wipe_unfinished",
    ];
    for (const code of codes) {
      const turkish = trCatalog.deadhand.refusal(code);
      expect(turkish).not.toBe(text.refusal(code));
      // `deadhand_failed` is the general line by design; every other code has its own.
      if (code !== "deadhand_failed") {
        expect(turkish).not.toBe(trCatalog.deadhand.refusal("unknown_code"));
        expect(text.refusal(code)).not.toBe(text.refusal("unknown_code"));
      }
    }
    const problems = [
      "password_empty",
      "duress_empty",
      "duress_mismatch",
      "shortcut_missing",
      "shortcut_unchanged",
      "shortcut_voice",
      "shortcut_unavailable",
      "period_unchanged",
      "proof_incomplete",
      "locked",
      "stale",
    ];
    for (const problem of problems) {
      expect(trCatalog.deadhand.problem(problem)).not.toBe(text.problem(problem));
      expect(text.problem(problem)).not.toBe(text.problem("unknown_problem"));
    }
  });
});

describe("the notice under the panic prompt's password field", () => {
  const text = enCatalog.deadhand;
  const lock = enCatalog.lock;

  it("says nothing before an entry, unless a backoff from earlier still runs", () => {
    expect(panicNotice(text, lock, null, null, 1_000)).toBeNull();
    expect(panicNotice(text, lock, null, 500, 1_000)).toBeNull();
    expect(panicNotice(text, lock, null, 6_000, 1_000)).toEqual({
      text: "Too many wrong passwords. Try again in 5 seconds.",
      waitMs: 5_000,
      tone: "wait",
    });
  });

  it("names a refused entry with the later of its wait and the status's", () => {
    const wrong = { code: "app_password_wrong", retryAtMs: 4_000 };
    expect(panicNotice(text, lock, wrong, null, 1_000)).toEqual({
      text: "That password is not right. Try again in 3 seconds.",
      waitMs: 3_000,
      tone: "error",
    });
    expect(panicNotice(text, lock, wrong, 9_000, 1_000)?.waitMs).toBe(8_000);
  });

  it("says a deadhand refusal in the deadhand's words, with no wait", () => {
    expect(panicNotice(text, lock, { code: "deadhand_panic_off", retryAtMs: null }, null, 1_000)).toEqual({
      text: "The panic shortcut is off. Nothing was wiped.",
      waitMs: 0,
      tone: "error",
    });
  });
});
