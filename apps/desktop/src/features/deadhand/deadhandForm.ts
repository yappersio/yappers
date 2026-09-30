// What the turn-on / change / turn-off dialog holds (test round 1, T44), as plain data the dialog
// edits and the flow reads: the app password, the trigger's own value, and the recovery proof. Pure,
// so the way a form becomes a request is a table the tests walk.

import type { DeadhandInactivityDays, DeadhandStatus } from "../../bridge/deadhandBridge";
import type { DeadhandRequest } from "./deadhandFlow";
import {
  pickProofPositions,
  type DeadhandMode,
  type DeadhandTrigger,
  type ProofInput,
} from "./deadhandModel";

/** The period a new inactivity wipe starts at in the dialog. */
export const DEFAULT_INACTIVITY_DAYS: DeadhandInactivityDays = 30;

/** How a turn-on proves the account outlives the wipe: the words asked for, or another device. */
export type ProofMode = "words" | "device";

export interface DeadhandForm {
  /** The app password, which every change asks for. */
  password: string;
  /** The panic shortcut chosen; `null` until one is. */
  shortcut: string | null;
  duress: string;
  repeat: string;
  days: DeadhandInactivityDays;
  proofMode: ProofMode;
  /** The zero-based phrase positions asked for, drawn once when the dialog opens. */
  positions: readonly [number, number, number];
  words: readonly [string, string, string];
}

/**
 * The form a dialog opens with: the trigger's current value where there is one, the words proof when
 * this device holds the recovery words and another device's otherwise, and three fresh positions.
 */
export function initialForm(
  status: DeadhandStatus,
  random: () => number = Math.random,
): DeadhandForm {
  return {
    password: "",
    shortcut: null,
    duress: "",
    repeat: "",
    days: status.inactivityDays ?? DEFAULT_INACTIVITY_DAYS,
    proofMode: status.recoveryWordsAvailable ? "words" : "device",
    positions: pickProofPositions(random),
    words: ["", "", ""],
  };
}

/** The request the form makes of `trigger` in `mode`; turning off asks for nothing but `null`. */
export function requestOf(
  trigger: DeadhandTrigger,
  mode: DeadhandMode,
  form: DeadhandForm,
): DeadhandRequest {
  const off = mode === "off";
  switch (trigger) {
    case "panic":
      return { trigger, shortcut: off ? null : form.shortcut };
    case "duress":
      return { trigger, duress: off ? null : form.duress, repeat: form.repeat };
    case "inactivity":
      return { trigger, days: off ? null : form.days };
  }
}

/** The proof a turn-on carries; none for a change or a turn-off, which ask for none. */
export function proofOf(mode: DeadhandMode, form: DeadhandForm): ProofInput | null {
  if (mode !== "on") return null;
  return form.proofMode === "device"
    ? { kind: "otherDevice" }
    : { kind: "words", positions: form.positions, words: form.words };
}

/** Whether the form holds anything a dismissal would lose: the value or the words typed. */
export function formTouched(form: DeadhandForm): boolean {
  return (
    form.shortcut !== null ||
    form.duress.length > 0 ||
    form.repeat.length > 0 ||
    form.words.some((word) => word.length > 0)
  );
}
