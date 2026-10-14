import { BridgeValidationError } from "./commandErrors";
// Deadhand bridge (test round 1, T44): a panic wipe, as Briar's panic button, GrapheneOS's duress
// PIN and Telegram's "delete my account if away for" work. Mirrors the five Tauri commands
// registered from `src-tauri/src/deadhand_commands.rs` -- `deadhand_status`, `deadhand_set_panic`,
// `deadhand_set_duress`, `deadhand_set_inactivity`, `deadhand_panic` -- and the `deadhand-changed`
// event the same module sends; the rules live in `src-tauri/src/state/deadhand.rs` and
// `crates/hub-app/src/deadhand.rs`. In short:
//   - Every trigger needs the app password (`appLockBridge.ts`): without one, `available` is false
//     and every trigger is off. Removing the password turns every trigger off first.
//   - Turning a trigger on, changing it or turning it off needs the app unlocked and the app
//     password (a wrong one backs off as an unlock does). Turning one on also needs a recovery
//     proof: three words of the recovery phrase (only where `recoveryWordsAvailable`), or another
//     active device of the account. Changing or turning off a trigger that is on needs none.
//   - The panic shortcut: a system-wide shortcut (`registerPanicShortcut`) opens a password
//     prompt; `panicWipe` with the right password wipes, a wrong one only refuses.
//   - The duress password: entered at the startup prompt or the lock screen (`unlockApp`), it
//     wipes instead of unlocking. It cannot be the app password, and the app password cannot become
//     it.
//   - The inactivity timer: 3, 7, 14, 30 or 90 days without the app unlocked wipes at the next
//     start (before any prompt), or while the app runs locked. It counts from `lastUnlockedAtMs`;
//     moving the computer's clock back can defeat it.
// A wipe deletes everything this app keeps on this device (keys and their keystore entries,
// messages, Space histories, attachments, caches, settings, the webview's storage) and the app
// restarts at onboarding. The call that wiped never settles: the window hides and the process
// restarts. Other people keep their copies, and the account's other devices keep theirs. The store
// is not encrypted at rest, so an SSD may keep deleted blocks readable to forensic tools.
// Every refusal rejects with the backend's `{ code, retryAtMs? }`: read it with `appLockRefusal`.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { registerGlobalShortcut, unregisterGlobalShortcut } from "./globalShortcutBridge";
import { assertBoolean, assertSafeCount, exactKeys, record, U16_MAX } from "./scopedValidation";

export const DEADHAND_CHANGED_EVENT = "deadhand-changed";

/** The periods the inactivity timer offers, in days (`DEADHAND_INACTIVITY_DAYS` in hub-app). */
export const DEADHAND_INACTIVITY_DAYS = [3, 7, 14, 30, 90] as const;
export type DeadhandInactivityDays = (typeof DEADHAND_INACTIVITY_DAYS)[number];

/** The longest panic shortcut, in bytes (`MAX_PANIC_SHORTCUT_BYTES` in hub-app). */
export const MAX_PANIC_SHORTCUT_BYTES = 64;

/** The number of recovery words a words proof carries (`BACKUP_VERIFICATION_WORDS`). */
export const RECOVERY_PROOF_WORDS = 3;

/** The highest zero-based word position a words proof may name: phrases have 12 or 24 words. */
export const MAX_RECOVERY_WORD_POSITION = 23;

const DAY_MS = 24 * 60 * 60 * 1_000;
const SHORTCUT_MODIFIERS = ["Control", "Alt", "Shift", "Super"] as const;
const MAX_SHORTCUT_KEY_BYTES = 24;
const SHORTCUT_KEY_PATTERN = /^[A-Za-z0-9]+$/u;

export interface DeadhandStatus {
  /** An app password is set: the triggers can be turned on. Without one every trigger is off. */
  available: boolean;
  /** The system-wide shortcut opening the panic prompt; `null` while the panic trigger is off. */
  panicShortcut: string | null;
  duressSet: boolean;
  /** The inactivity timer's period; `null` while it is off. */
  inactivityDays: DeadhandInactivityDays | null;
  /** While the timer is on: the last time the app was known unlocked (Unix ms), counted from. */
  lastUnlockedAtMs: number | null;
  /** While the timer is on: when it wipes unless the app is unlocked before (Unix ms). */
  wipeDueAtMs: number | null;
  /** This device holds the recovery words: a words proof can turn a trigger on. */
  recoveryWordsAvailable: boolean;
  /** Grows with every change in the backend process: of two statuses, the higher `seq` is newer. */
  seq: number;
}

/** What proves that the account outlives a wipe; positions are zero-based in the phrase. */
export type DeadhandRecoveryProof =
  | { kind: "otherDevice" }
  | { kind: "words"; positions: [number, number, number]; words: [string, string, string] };

/**
 * The stable codes a deadhand command refuses with beside the app lock's own
 * (`app_password_wrong`, `app_password_throttled`, `app_locked`, `app_password_not_set`...; see
 * `AppLockErrorCode`). `deadhand_wipe_unfinished` is a startup failure: a wipe could not finish
 * before the store opens, nothing opens, and the next start tries again.
 */
export type DeadhandErrorCode =
  | "deadhand_recovery_proof_required"
  | "deadhand_recovery_words_wrong"
  | "deadhand_recovery_words_unavailable"
  | "deadhand_no_other_device"
  | "deadhand_duress_same_as_password"
  | "deadhand_shortcut_invalid"
  | "deadhand_period_invalid"
  | "deadhand_panic_off"
  | "deadhand_wiping"
  | "deadhand_failed"
  | "deadhand_wipe_unfinished"
  | "app_password_same_as_duress";

function isInactivityDays(value: unknown): value is DeadhandInactivityDays {
  return (DEADHAND_INACTIVITY_DAYS as readonly unknown[]).includes(value);
}

/**
 * Whether `value` is a panic shortcut the backend takes: one to four distinct modifiers
 * (`Control`, `Alt`, `Shift`, `Super`), then one key code (`KeyP`, `F12`...), joined by `+`, as
 * `scopedVoiceAccelerator` builds a key binding. At least one modifier: a bare key would be taken
 * from every other app.
 */
export function isPanicShortcut(value: unknown): value is string {
  if (typeof value !== "string" || value.length > MAX_PANIC_SHORTCUT_BYTES) return false;
  const parts = value.split("+");
  const key = parts.pop() ?? "";
  const modifiers = parts;
  return (
    key.length > 0 &&
    key.length <= MAX_SHORTCUT_KEY_BYTES &&
    SHORTCUT_KEY_PATTERN.test(key) &&
    !(SHORTCUT_MODIFIERS as readonly string[]).includes(key) &&
    modifiers.length > 0 &&
    modifiers.every((modifier) => (SHORTCUT_MODIFIERS as readonly string[]).includes(modifier)) &&
    new Set(modifiers).size === modifiers.length
  );
}

export function parseDeadhandStatus(value: unknown, context = "Deadhand status"): DeadhandStatus {
  const status = record(value, context);
  exactKeys(
    status,
    [
      "available",
      "panicShortcut",
      "duressSet",
      "inactivityDays",
      "lastUnlockedAtMs",
      "wipeDueAtMs",
      "recoveryWordsAvailable",
      "seq",
    ],
    context,
  );
  assertBoolean(status.available, `${context} available`);
  if (status.panicShortcut !== null && !isPanicShortcut(status.panicShortcut)) {
    throw new BridgeValidationError(`${context} panicShortcut is invalid`);
  }
  assertBoolean(status.duressSet, `${context} duressSet`);
  if (status.inactivityDays !== null) {
    assertSafeCount(status.inactivityDays, `${context} inactivityDays`, U16_MAX);
    if (!isInactivityDays(status.inactivityDays)) {
      throw new BridgeValidationError(`${context} inactivityDays is invalid`);
    }
  }
  if (status.lastUnlockedAtMs !== null) {
    assertSafeCount(status.lastUnlockedAtMs, `${context} lastUnlockedAtMs`);
  }
  if (status.wipeDueAtMs !== null) assertSafeCount(status.wipeDueAtMs, `${context} wipeDueAtMs`);
  assertBoolean(status.recoveryWordsAvailable, `${context} recoveryWordsAvailable`);
  assertSafeCount(status.seq, `${context} seq`);
  const timer = status.inactivityDays;
  const timerConsistent =
    timer === null
      ? status.lastUnlockedAtMs === null && status.wipeDueAtMs === null
      : status.lastUnlockedAtMs !== null &&
        status.wipeDueAtMs === status.lastUnlockedAtMs + timer * DAY_MS;
  const armed = status.panicShortcut !== null || status.duressSet || timer !== null;
  if (!timerConsistent || (armed && !status.available)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return {
    available: status.available,
    panicShortcut: status.panicShortcut,
    duressSet: status.duressSet,
    inactivityDays: timer,
    lastUnlockedAtMs: status.lastUnlockedAtMs,
    wipeDueAtMs: status.wipeDueAtMs,
    recoveryWordsAvailable: status.recoveryWordsAvailable,
    seq: status.seq,
  };
}

function passwordArgument(value: string, field: string): string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function proofArgument(proof: DeadhandRecoveryProof | null): DeadhandRecoveryProof | null {
  if (proof === null) return null;
  if (proof.kind === "otherDevice") return { kind: "otherDevice" };
  const { positions, words } = proof;
  const valid =
    Array.isArray(positions) &&
    Array.isArray(words) &&
    positions.length === RECOVERY_PROOF_WORDS &&
    words.length === RECOVERY_PROOF_WORDS &&
    positions.every(
      (position) =>
        Number.isInteger(position) && position >= 0 && position <= MAX_RECOVERY_WORD_POSITION,
    ) &&
    new Set(positions).size === RECOVERY_PROOF_WORDS &&
    words.every((word) => typeof word === "string" && word.trim().length > 0);
  if (!valid) throw new BridgeValidationError("proof is invalid");
  return { kind: "words", positions: [...positions], words: [...words] };
}

export async function getDeadhandStatus(): Promise<DeadhandStatus> {
  return invoke<unknown>("deadhand_status").then((value) => parseDeadhandStatus(value));
}

/**
 * Turns the panic trigger on with `shortcut` (see {@link isPanicShortcut}), changes the shortcut,
 * or turns it off (`null`). Turning it on needs `proof`.
 */
export async function setPanicShortcut(
  password: string,
  shortcut: string | null,
  proof: DeadhandRecoveryProof | null,
): Promise<DeadhandStatus> {
  if (shortcut !== null && !isPanicShortcut(shortcut)) throw new BridgeValidationError("shortcut is invalid");
  return invoke<unknown>("deadhand_set_panic", {
    password: passwordArgument(password, "password"),
    shortcut,
    proof: proofArgument(proof),
  }).then((value) => parseDeadhandStatus(value));
}

/** Sets the duress password, changes it, or turns it off (`null`). Turning it on needs `proof`. */
export async function setDuressPassword(
  password: string,
  duressPassword: string | null,
  proof: DeadhandRecoveryProof | null,
): Promise<DeadhandStatus> {
  return invoke<unknown>("deadhand_set_duress", {
    password: passwordArgument(password, "password"),
    duressPassword:
      duressPassword === null ? null : passwordArgument(duressPassword, "duressPassword"),
    proof: proofArgument(proof),
  }).then((value) => parseDeadhandStatus(value));
}

/** Turns the inactivity timer on for `days`, changes its period, or turns it off (`null`). */
export async function setInactivityTimer(
  password: string,
  days: DeadhandInactivityDays | null,
  proof: DeadhandRecoveryProof | null,
): Promise<DeadhandStatus> {
  if (days !== null && !isInactivityDays(days)) throw new BridgeValidationError("days is invalid");
  return invoke<unknown>("deadhand_set_inactivity", {
    password: passwordArgument(password, "password"),
    days,
    proof: proofArgument(proof),
  }).then((value) => parseDeadhandStatus(value));
}

/**
 * The panic prompt's entry, locked or not. The right password (or the duress password) wipes this
 * device and restarts the app: the promise never settles. A wrong one rejects with
 * `app_password_wrong` and its `retryAtMs`, and wipes nothing.
 */
export async function panicWipe(password: string): Promise<never> {
  await invoke<unknown>("deadhand_panic", { password: passwordArgument(password, "password") });
  return new Promise<never>(() => undefined);
}

/** Hands on every well-formed `deadhand-changed` event. */
export function listenForDeadhand(onStatus: (status: DeadhandStatus) => void): Promise<UnlistenFn> {
  return listen<unknown>(DEADHAND_CHANGED_EVENT, (event) => {
    let parsed: DeadhandStatus;
    try {
      parsed = parseDeadhandStatus(event.payload, "Deadhand event");
    } catch {
      return;
    }
    onStatus(parsed);
  });
}

/**
 * Follows the deadhand: reads the status once and hears every event after, handing on each status
 * newer than the last one handed on (by `seq`, so a late read never undoes an event). Returns the
 * stop; nothing is handed on after it.
 */
export function followDeadhand(onStatus: (status: DeadhandStatus) => void): () => void {
  let stopped = false;
  let lastSeq = -1;
  let unlisten: UnlistenFn | null = null;
  const handOn = (status: DeadhandStatus) => {
    if (stopped || status.seq < lastSeq) return;
    lastSeq = status.seq;
    onStatus(status);
  };
  void listenForDeadhand(handOn).then(
    (stopListening) => {
      if (stopped) stopListening();
      else unlisten = stopListening;
    },
    () => undefined,
  );
  void getDeadhandStatus().then(handOn, () => undefined);
  return () => {
    stopped = true;
    unlisten?.();
  };
}

/**
 * Registers the panic shortcut system-wide, so it works while the app sits in the tray, and calls
 * `onPressed` on each press (a release does nothing). It shares the one global-shortcut plugin
 * with push-to-talk: the same accelerator for both would take it from push-to-talk. A key another
 * app holds rejects.
 */
export async function registerPanicShortcut(
  accelerator: string,
  onPressed: () => void,
): Promise<void> {
  if (!isPanicShortcut(accelerator)) throw new BridgeValidationError("accelerator is invalid");
  await registerGlobalShortcut(accelerator, (state) => {
    if (state === "pressed") onPressed();
  });
}

export async function unregisterPanicShortcut(accelerator: string): Promise<void> {
  await unregisterGlobalShortcut(accelerator);
}
