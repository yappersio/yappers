// The pure rules of Panic and deadhand's UI (test round 1, T44): which triggers are on, what a form
// does to one, the three recovery words asked for, the shortcut a key press names, and what each
// refusal and problem says. No React, no store, no bridge calls, so every rule is a table the tests
// walk.

import type { AppLockRefusal } from "../../bridge/appLockBridge";
import {
  isPanicShortcut,
  RECOVERY_PROOF_WORDS,
  type DeadhandRecoveryProof,
  type DeadhandStatus,
} from "../../bridge/deadhandBridge";
import type { MessageCatalog } from "../../i18n/types";
import {
  backoffRemainingMs,
  latestRetryAt,
  refusalText,
  type UnlockNotice,
} from "../lock/lockModel";
import {
  scopedVoiceAccelerator,
  scopedVoiceBindingFromEvent,
  scopedVoiceKeyCap,
  type ScopedVoiceKeyEvent,
  type ScopedVoiceKeyLabels,
} from "../scopedSpaces/scopedVoiceKeyBinding";

// -- The triggers -------------------------------------------------------------------------------

export type DeadhandTrigger = "panic" | "duress" | "inactivity";

export const DEADHAND_TRIGGERS: readonly DeadhandTrigger[] = ["panic", "duress", "inactivity"];

/** What a form does to a trigger: turns it on (it was off), changes it, or turns it off. */
export type DeadhandMode = "on" | "change" | "off";

export function isTriggerOn(status: DeadhandStatus, trigger: DeadhandTrigger): boolean {
  switch (trigger) {
    case "panic":
      return status.panicShortcut !== null;
    case "duress":
      return status.duressSet;
    case "inactivity":
      return status.inactivityDays !== null;
  }
}

/** The triggers that are on, in display order; none while the status is not known. */
export function armedTriggers(status: DeadhandStatus | null): DeadhandTrigger[] {
  if (status === null) return [];
  return DEADHAND_TRIGGERS.filter((trigger) => isTriggerOn(status, trigger));
}

/** Whether a trigger can be turned on: an app password stands. */
export function triggersAvailable(status: DeadhandStatus | null): boolean {
  return status !== null && status.available;
}

// -- The recovery words -------------------------------------------------------------------------

/** The zero-based phrase positions a words proof may ask for: the first twelve, which every phrase has. */
export const PROOF_POSITION_POOL = 12;

/**
 * Three distinct positions in the phrase, ascending, drawn with `random` (0 up to 1, exclusive) by a
 * partial Fisher-Yates shuffle, so each position is as likely as any other.
 */
export function pickProofPositions(random: () => number = Math.random): [number, number, number] {
  const pool = Array.from({ length: PROOF_POSITION_POOL }, (_, index) => index);
  for (let index = 0; index < RECOVERY_PROOF_WORDS; index += 1) {
    const span = pool.length - index;
    const other = index + Math.min(Math.floor(random() * span), span - 1);
    const held = pool[index] ?? 0;
    pool[index] = pool[other] ?? 0;
    pool[other] = held;
  }
  const [first, second, third] = pool.slice(0, RECOVERY_PROOF_WORDS).sort((a, b) => a - b);
  return [first ?? 0, second ?? 1, third ?? 2];
}

/** What a form holds of the proof: the words typed for the asked positions, or another device. */
export type ProofInput =
  | { kind: "otherDevice" }
  | {
      kind: "words";
      positions: readonly [number, number, number];
      words: readonly [string, string, string];
    };

/** The proof the bridge takes, or `null` while a word is still missing. */
export function buildProof(input: ProofInput): DeadhandRecoveryProof | null {
  if (input.kind === "otherDevice") return { kind: "otherDevice" };
  const [first, second, third] = input.words.map((word) => word.trim());
  if (!first || !second || !third) return null;
  const [one, two, three] = input.positions;
  return { kind: "words", positions: [one, two, three], words: [first, second, third] };
}

// -- The panic shortcut -------------------------------------------------------------------------

export type ShortcutCapture =
  | { ok: true; accelerator: string }
  /** `not_a_key`: a modifier alone or a key with no usable code; `no_modifier`: nothing held with it. */
  | { ok: false; problem: "not_a_key" | "no_modifier" };

/**
 * The accelerator a key press names, as `tauri-plugin-global-shortcut` parses it. Shift alone is not
 * enough: it would take a capital letter from every other app, so the key needs Ctrl, Alt or Win.
 */
export function captureShortcut(event: ScopedVoiceKeyEvent): ShortcutCapture {
  const binding = scopedVoiceBindingFromEvent(event);
  if (binding === null) return { ok: false, problem: "not_a_key" };
  if (!binding.ctrl && !binding.alt && !binding.meta) return { ok: false, problem: "no_modifier" };
  const accelerator = scopedVoiceAccelerator(binding);
  return isPanicShortcut(accelerator)
    ? { ok: true, accelerator }
    : { ok: false, problem: "not_a_key" };
}

/** The accelerator as the keys a person reads (`Ctrl`, `Alt`, `P`), for the key caps. */
export function shortcutKeys(accelerator: string, labels: ScopedVoiceKeyLabels): string[] {
  const parts = accelerator.split("+");
  const key = parts.pop() ?? "";
  const modifiers: Readonly<Record<string, string>> = {
    Control: labels.modifierCtrl,
    Alt: labels.modifierAlt,
    Shift: labels.modifierShift,
    Super: labels.modifierMeta,
  };
  return [...parts.map((part) => modifiers[part] ?? part), labels.keyName(key, scopedVoiceKeyCap(key))];
}

// -- What a form checks, and what a refusal says ------------------------------------------------

/** What a form's own check finds wrong, before anything is sent; each has its line in the catalog. */
export type DeadhandProblem =
  | "password_empty"
  | "password_too_long"
  | "duress_empty"
  | "duress_too_long"
  | "duress_mismatch"
  | "shortcut_missing"
  | "shortcut_unchanged"
  | "shortcut_voice"
  | "shortcut_unavailable"
  | "period_unchanged"
  | "proof_incomplete"
  /** The app is locked. */
  | "locked"
  /** The settings are not what the form needs (the password went, or the trigger changed meanwhile). */
  | "stale";

/** The refusals of the deadhand commands; the app password's own are `lock.refusal`'s. */
const DEADHAND_REFUSALS: ReadonlySet<string> = new Set([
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
]);

/**
 * The line a refused command earns at `now`: a deadhand refusal in the deadhand catalog's words, an
 * app password refusal in the lock catalog's, a wrong or backed-off entry with the wait that is left.
 */
export function refusalLine(
  text: MessageCatalog["deadhand"],
  lockText: MessageCatalog["lock"],
  refusal: AppLockRefusal,
  now: number,
): string {
  if (DEADHAND_REFUSALS.has(refusal.code)) return text.refusal(refusal.code);
  return refusalText(lockText, refusal, backoffRemainingMs(refusal.retryAtMs, now));
}

/**
 * The notice under the panic prompt's password field, as the unlock prompt's: the last refusal with
 * its wait, or, when there is none yet and the password's backoff from earlier still runs
 * (`statusRetryAtMs`), the wait alone; `null` when nothing is to be said. A refusal that is not the
 * password's (the trigger went off, a wipe runs already) says so in the deadhand's words.
 */
export function panicNotice(
  text: MessageCatalog["deadhand"],
  lockText: MessageCatalog["lock"],
  problem: AppLockRefusal | null,
  statusRetryAtMs: number | null,
  now: number,
): UnlockNotice | null {
  const until = latestRetryAt(problem?.retryAtMs ?? null, statusRetryAtMs);
  const waitMs = backoffRemainingMs(until, now);
  if (problem !== null) {
    return {
      text: refusalLine(text, lockText, { code: problem.code, retryAtMs: until }, now),
      waitMs,
      tone: "error",
    };
  }
  if (waitMs === 0) return null;
  const held: AppLockRefusal = { code: "app_password_throttled", retryAtMs: until };
  return { text: refusalLine(text, lockText, held, now), waitMs, tone: "wait" };
}
