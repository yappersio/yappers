import { describe, expect, it } from "vitest";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import {
  DEFAULT_INACTIVITY_DAYS,
  formTouched,
  initialForm,
  proofOf,
  requestOf,
} from "./deadhandForm";

const STATUS: DeadhandStatus = {
  available: true,
  panicShortcut: null,
  duressSet: false,
  inactivityDays: null,
  lastUnlockedAtMs: null,
  wipeDueAtMs: null,
  recoveryWordsAvailable: true,
  seq: 1,
};

describe("the form a dialog opens with", () => {
  it("asks for words where this device holds them, and another device where it does not", () => {
    expect(initialForm(STATUS).proofMode).toBe("words");
    expect(initialForm({ ...STATUS, recoveryWordsAvailable: false }).proofMode).toBe("device");
  });

  it("starts the period at the current one, else at the default", () => {
    expect(initialForm(STATUS).days).toBe(DEFAULT_INACTIVITY_DAYS);
    const armed: DeadhandStatus = {
      ...STATUS,
      inactivityDays: 7,
      lastUnlockedAtMs: 1_000,
      wipeDueAtMs: 1_000 + 7 * 24 * 60 * 60 * 1_000,
    };
    expect(initialForm(armed).days).toBe(7);
  });

  it("starts empty, with three fresh positions of the random source", () => {
    const form = initialForm(STATUS, () => 0);
    expect(form).toMatchObject({
      password: "",
      shortcut: null,
      duress: "",
      repeat: "",
      words: ["", "", ""],
      positions: [0, 1, 2],
    });
  });
});

describe("the request a form makes", () => {
  const filled = {
    ...initialForm(STATUS, () => 0),
    password: "hub-preview",
    shortcut: "Control+Alt+KeyP",
    duress: "second",
    repeat: "second",
    days: 14 as const,
  };

  it("asks for the trigger's own value when it is turning on or changing", () => {
    expect(requestOf("panic", "on", filled)).toEqual({ trigger: "panic", shortcut: "Control+Alt+KeyP" });
    expect(requestOf("panic", "change", filled)).toEqual({
      trigger: "panic",
      shortcut: "Control+Alt+KeyP",
    });
    expect(requestOf("duress", "on", filled)).toEqual({
      trigger: "duress",
      duress: "second",
      repeat: "second",
    });
    expect(requestOf("inactivity", "change", filled)).toEqual({ trigger: "inactivity", days: 14 });
  });

  it("asks for nothing but off when it is turning a trigger off", () => {
    expect(requestOf("panic", "off", filled)).toEqual({ trigger: "panic", shortcut: null });
    expect(requestOf("duress", "off", filled)).toMatchObject({ trigger: "duress", duress: null });
    expect(requestOf("inactivity", "off", filled)).toEqual({ trigger: "inactivity", days: null });
  });
});

describe("the proof a form carries", () => {
  const form = { ...initialForm(STATUS, () => 0), words: ["a", "b", "c"] as const };

  it("carries the words for the asked positions when turning on", () => {
    expect(proofOf("on", form)).toEqual({ kind: "words", positions: [0, 1, 2], words: ["a", "b", "c"] });
  });

  it("carries another device when the person chose it", () => {
    expect(proofOf("on", { ...form, proofMode: "device" })).toEqual({ kind: "otherDevice" });
  });

  it("carries none for a change or a turn-off, which ask for none", () => {
    expect(proofOf("change", form)).toBeNull();
    expect(proofOf("off", form)).toBeNull();
  });
});

describe("what a dismissal would lose", () => {
  const empty = initialForm(STATUS);

  it("counts the value and the words, and not the password alone", () => {
    expect(formTouched(empty)).toBe(false);
    expect(formTouched({ ...empty, password: "x" })).toBe(false);
    expect(formTouched({ ...empty, shortcut: "Control+Alt+KeyP" })).toBe(true);
    expect(formTouched({ ...empty, duress: "x" })).toBe(true);
    expect(formTouched({ ...empty, repeat: "x" })).toBe(true);
    expect(formTouched({ ...empty, words: ["", "a", ""] })).toBe(true);
  });
});
