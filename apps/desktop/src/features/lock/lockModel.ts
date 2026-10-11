// The pure rules of the app password and the lock screen (test round 1, T30): how long a backed-off
// entry still waits, what a password may be, how strong it looks, what each refusal of the lock
// commands says, and the clock's minute. No React, no store, no bridge calls, so every rule is a
// table the tests walk.

import { MAX_APP_PASSWORD_BYTES, type AppLockRefusal } from "../../bridge/appLockBridge";
import type { MessageCatalog } from "../../i18n/types";

// -- The wait after a refused entry -------------------------------------------------------------

/** Milliseconds until `retryAtMs`; 0 with no backoff, or once it has passed. */
export function backoffRemainingMs(retryAtMs: number | null, now: number): number {
  return retryAtMs === null ? 0 : Math.max(0, retryAtMs - now);
}

/** The later of two backoff dates (`null`: none); the entry waits for the last of them. */
export function latestRetryAt(a: number | null, b: number | null): number | null {
  if (a === null) return b;
  return b === null ? a : Math.max(a, b);
}

/** A wait in whole minutes and seconds, rounded up: any wait left says at least one second. */
export function waitParts(remainingMs: number): { minutes: number; seconds: number } {
  const total = Math.max(0, Math.ceil(remainingMs / 1000));
  return { minutes: Math.floor(total / 60), seconds: total % 60 };
}

// -- What a password may be ---------------------------------------------------------------------

export type PasswordProblem = "empty" | "too_long";

const encoder = new TextEncoder();

/** The password's length in UTF-8 bytes, which the backend limits (1,024). */
export function passwordBytes(value: string): number {
  return encoder.encode(value).byteLength;
}

/**
 * Why the backend would refuse `value` as a password, else `null`. It is used as typed, without
 * trimming or normalization. A string of more characters than the limit is too long whatever its
 * characters, which spares encoding a huge paste.
 */
export function passwordProblem(value: string): PasswordProblem | null {
  if (value.length === 0) return "empty";
  if (value.length > MAX_APP_PASSWORD_BYTES) return "too_long";
  return passwordBytes(value) > MAX_APP_PASSWORD_BYTES ? "too_long" : null;
}

export type PasswordStrengthLevel = "empty" | "weak" | "fair" | "good" | "strong";

export interface PasswordStrength {
  level: PasswordStrengthLevel;
  /** 0 to 1, for the meter. */
  ratio: number;
}

const COMMON_PASSWORDS: ReadonlySet<string> = new Set([
  "password",
  "password1",
  "passw0rd",
  "123456",
  "1234567",
  "12345678",
  "123456789",
  "1234567890",
  "qwerty",
  "qwerty123",
  "qwertyuiop",
  "abc123",
  "letmein",
  "welcome",
  "admin",
  "iloveyou",
  "monkey",
  "dragon",
  "football",
  "sifre",
  "parola",
  "hub",
  "hubhubhub",
]);

const LEVEL_RATIO: Record<PasswordStrengthLevel, number> = {
  empty: 0,
  weak: 0.25,
  fair: 0.5,
  good: 0.75,
  strong: 1,
};

/** The size of the alphabet the characters of `chars` draw on (an over-estimate, like any pool count). */
function alphabetSize(chars: readonly string[]): number {
  const has = (pattern: RegExp) => chars.some((char) => pattern.test(char));
  let size = 0;
  if (has(/\p{Ll}/u)) size += 26;
  if (has(/\p{Lu}/u)) size += 26;
  if (has(/\p{Nd}/u)) size += 10;
  if (has(/[\p{P}\p{S}]/u)) size += 33;
  if (has(/\s/u)) size += 1;
  if (has(/[\p{Lo}\p{Lm}\p{Lt}]/u)) size += 50;
  return Math.max(size, 2);
}

/**
 * A rough, honest estimate of how hard `value` is to guess, for a hint and never a rule: the
 * length counts each new character in full and each repeat or step of a run ("aaa", "abc",
 * "321") at a quarter, times the alphabet's bits; a short password or a very common one is weak
 * whatever its bits. It knows no dictionary, so its bands are deliberately strict.
 */
export function passwordStrength(value: string): PasswordStrength {
  const chars = [...value];
  if (chars.length === 0) return { level: "empty", ratio: LEVEL_RATIO.empty };
  if (chars.length < 8 || COMMON_PASSWORDS.has(value.toLowerCase())) {
    return { level: "weak", ratio: LEVEL_RATIO.weak };
  }
  const seen = new Set<string>();
  let previous: number | null = null;
  let effective = 0;
  for (const char of chars) {
    const code = char.codePointAt(0) ?? 0;
    const step = previous === null ? 0 : code - previous;
    effective += seen.has(char) || step === 1 || step === -1 ? 0.25 : 1;
    seen.add(char);
    previous = code;
  }
  const bits = effective * Math.log2(alphabetSize(chars));
  const level: PasswordStrengthLevel =
    bits < 50 ? "weak" : bits < 75 ? "fair" : bits < 100 ? "good" : "strong";
  return { level, ratio: LEVEL_RATIO[level] };
}

/** Whether the Caps Lock key is on, from a key event (`getModifierState`); `false` where unknown. */
export function capsLockOn(event: { getModifierState?: (key: string) => boolean }): boolean {
  return typeof event.getModifierState === "function" && event.getModifierState("CapsLock");
}

// -- The idle timeout ---------------------------------------------------------------------------

/** The idle choices, in minutes of no input; 0 is off. */
export const IDLE_LOCK_MINUTES = [0, 1, 5, 15, 30, 60] as const;
export type IdleLockMinutes = (typeof IDLE_LOCK_MINUTES)[number];

/** What a device with an app password locks after until its person chooses otherwise. */
export const DEFAULT_IDLE_LOCK_MINUTES: IdleLockMinutes = 15;

export function isIdleLockMinutes(value: unknown): value is IdleLockMinutes {
  return (IDLE_LOCK_MINUTES as readonly unknown[]).includes(value);
}

// -- The clock ----------------------------------------------------------------------------------

/** Milliseconds until the clock's minute changes (a full minute exactly on the boundary). */
export function msUntilNextMinute(now: number): number {
  return 60_000 - (((now % 60_000) + 60_000) % 60_000);
}

/**
 * The clock's hour and minute in the language's own style ("2:32 PM", "14:32"). The hour is
 * whatever the locale writes: one or two digits. `timeZone` is an IANA name; left out, the device's
 * own zone, which is what the lock screen shows.
 */
export function formatClockTime(now: number, localeTag: string, timeZone?: string): string {
  return new Intl.DateTimeFormat(localeTag, { hour: "numeric", minute: "2-digit", timeZone }).format(now);
}

/** The clock's date: weekday, month and day in the language's own order and words. */
export function formatClockDate(now: number, localeTag: string, timeZone?: string): string {
  return new Intl.DateTimeFormat(localeTag, { weekday: "long", month: "long", day: "numeric", timeZone }).format(now);
}

// -- What a refusal says ------------------------------------------------------------------------

/** The refusals of the lock commands, by what the person is told; anything else is `failed`. */
export type LockRefusalKind =
  | "wrong"
  | "throttled"
  | "current_required"
  | "empty"
  | "too_long"
  | "locked"
  | "not_set"
  | "no_account"
  | "keystore_unavailable"
  | "keystore_failed"
  | "conflict"
  | "unavailable"
  | "failed";

export function lockRefusalKind(code: string): LockRefusalKind {
  switch (code) {
    case "app_password_wrong":
      return "wrong";
    case "app_password_throttled":
      return "throttled";
    case "app_password_current_required":
      return "current_required";
    case "app_password_empty":
      return "empty";
    case "app_password_too_long":
      return "too_long";
    case "app_locked":
      return "locked";
    case "app_password_not_set":
      return "not_set";
    case "app_password_no_account":
      return "no_account";
    case "app_password_keystore_unavailable":
      return "keystore_unavailable";
    case "app_password_keystore_failed":
      return "keystore_failed";
    case "app_password_conflict":
      return "conflict";
    case "backend_unavailable":
      return "unavailable";
    default:
      return "failed";
  }
}

/** Whether the refusal means the app's lock state is not what the screen shows: read it again. */
export function refusalNeedsFreshStatus(kind: LockRefusalKind): boolean {
  return kind === "not_set" || kind === "conflict" || kind === "locked";
}

/**
 * The line a refusal earns, with the wait when one is still running: "That password is not
 * right. Try again in 12 seconds." Only a wrong or backed-off entry carries a wait.
 */
export function refusalText(
  text: MessageCatalog["lock"],
  refusal: AppLockRefusal,
  remainingMs: number,
): string {
  const kind = lockRefusalKind(refusal.code);
  const base = text.refusal(refusal.code);
  if ((kind !== "wrong" && kind !== "throttled") || remainingMs <= 0) return base;
  const { minutes, seconds } = waitParts(remainingMs);
  return `${base} ${text.retryIn(minutes, seconds)}`;
}

/** What the password prompt tells about the last refused entry and the wait still running. */
export interface UnlockNotice {
  text: string;
  /** Milliseconds still to wait; 0 when a new entry may be sent. */
  waitMs: number;
  /** `error`: an entry was refused; `wait`: no entry was made, a backoff from before still runs. */
  tone: "error" | "wait";
}

/**
 * The notice under the password field: the last refusal with its wait, or, when there is none yet
 * a backoff from an earlier run of the app still holds (`statusRetryAtMs`), the wait alone.
 * `null` when nothing is to be said.
 */
export function unlockNotice(
  text: MessageCatalog["lock"],
  problem: AppLockRefusal | null,
  statusRetryAtMs: number | null,
  now: number,
): UnlockNotice | null {
  const until = latestRetryAt(problem?.retryAtMs ?? null, statusRetryAtMs);
  const waitMs = backoffRemainingMs(until, now);
  if (problem !== null) return { text: refusalText(text, problem, waitMs), waitMs, tone: "error" };
  if (waitMs === 0) return null;
  const held: AppLockRefusal = { code: "app_password_throttled", retryAtMs: until };
  return { text: refusalText(text, held, waitMs), waitMs, tone: "wait" };
}
