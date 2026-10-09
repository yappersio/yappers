// App password and app lock bridge (test round 1, T30), as Telegram Desktop's local passcode
// works. Mirrors the five Tauri commands registered from `src-tauri/src/app_lock_commands.rs` --
// `app_password_status`, `app_password_set`, `app_password_remove`, `app_unlock`, `app_lock` --
// and the `app-lock-changed` event the same module sends; the rules live in
// `src-tauri/src/state/app_lock.rs`. In short:
//   - Without a password nothing changes: no lock, no prompt; `lockApp` and `unlockApp` refuse
//     with `app_password_not_set`.
//   - With one, the app starts locked with the keys sealed (`keysSealed`): nothing connects until
//     `unlockApp`. `lockApp` locks the UI again (by hand, or after the idle minutes the UI counts);
//     the network, sync, calls and notifications keep running, and notifications carry no content
//     while `locked`.
//   - Wrong entries back off exponentially, across restarts: the status and the refusals carry
//     `retryAtMs`, the Unix millisecond before which an entry is refused.
//   - Setting, changing or removing the password needs the app unlocked; changing or removing it
//     needs the current one.
// An account is created or imported with a password through `createAccount(password)` and
// `importAccount(words, password)` in `backend.ts`.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { assertBoolean, assertSafeCount, exactKeys, record } from "./scopedValidation";

export const APP_LOCK_CHANGED_EVENT = "app-lock-changed";

/** The longest app password, in UTF-8 bytes (`MAX_APP_PASSWORD_BYTES` in `state/app_lock.rs`). */
export const MAX_APP_PASSWORD_BYTES = 1024;

export interface AppLockStatus {
  /** This device's keys are sealed with an app password. */
  passwordSet: boolean;
  /** The UI is locked: show the password prompt and no content. */
  locked: boolean;
  /** The password was not entered since the app started: nothing connects yet. Implies `locked`. */
  keysSealed: boolean;
  /** Before this Unix millisecond a password entry is refused as backed off; `null` without backoff. */
  retryAtMs: number | null;
  /** Grows with every change in the backend process: of two statuses, the higher `seq` is newer. */
  seq: number;
}

/** The stable codes the app lock commands refuse with (`AppLockErrorKind` in `state/app_lock.rs`). */
export type AppLockErrorCode =
  | "app_password_not_set"
  | "app_password_current_required"
  | "app_password_empty"
  | "app_password_too_long"
  | "app_password_wrong"
  | "app_password_throttled"
  | "app_locked"
  | "app_password_no_account"
  | "app_password_keystore_unavailable"
  | "app_password_keystore_failed"
  | "app_password_conflict"
  | "app_password_restore_pending"
  | "app_password_failed";

/** A refused command: its code, and for a wrong or backed-off entry when the next one is allowed. */
export interface AppLockRefusal {
  code: string;
  retryAtMs: number | null;
}

export function parseAppLockStatus(value: unknown, context = "App lock status"): AppLockStatus {
  const status = record(value, context);
  exactKeys(status, ["passwordSet", "locked", "keysSealed", "retryAtMs", "seq"], context);
  assertBoolean(status.passwordSet, `${context} passwordSet`);
  assertBoolean(status.locked, `${context} locked`);
  assertBoolean(status.keysSealed, `${context} keysSealed`);
  if (status.retryAtMs !== null) assertSafeCount(status.retryAtMs, `${context} retryAtMs`);
  assertSafeCount(status.seq, `${context} seq`);
  const consistent =
    (status.passwordSet || (!status.locked && !status.keysSealed)) &&
    (!status.keysSealed || status.locked);
  if (!consistent) throw new Error(`${context} is invalid`);
  return {
    passwordSet: status.passwordSet,
    locked: status.locked,
    keysSealed: status.keysSealed,
    retryAtMs: status.retryAtMs,
    seq: status.seq,
  };
}

/** The code and backoff of an app lock command's rejection. */
export function appLockRefusal(error: unknown): AppLockRefusal {
  if (typeof error !== "object" || error === null || !("code" in error)) {
    return { code: "backend_unavailable", retryAtMs: null };
  }
  const { code, retryAtMs } = error as { code: unknown; retryAtMs?: unknown };
  return {
    code: String(code),
    retryAtMs:
      typeof retryAtMs === "number" && Number.isSafeInteger(retryAtMs) && retryAtMs >= 0
        ? retryAtMs
        : null,
  };
}

function passwordArgument(value: string, field: string): string {
  if (typeof value !== "string") throw new Error(`${field} is invalid`);
  return value;
}

export async function getAppLockStatus(): Promise<AppLockStatus> {
  return invoke<unknown>("app_password_status").then(parseAppLockStatus);
}

/**
 * Seals this device's keys with `newPassword`, or changes the password: `currentPassword` is
 * `null` when none is set and the current one otherwise. A refusal rejects with the backend's
 * `{ code, retryAtMs? }` (see {@link appLockRefusal}).
 */
export async function setAppPassword(
  currentPassword: string | null,
  newPassword: string,
): Promise<AppLockStatus> {
  return invoke<unknown>("app_password_set", {
    currentPassword:
      currentPassword === null ? null : passwordArgument(currentPassword, "currentPassword"),
    newPassword: passwordArgument(newPassword, "newPassword"),
  }).then(parseAppLockStatus);
}

/** Seals the keys back to the OS keystore once `currentPassword` is checked. */
export async function removeAppPassword(currentPassword: string): Promise<AppLockStatus> {
  return invoke<unknown>("app_password_remove", {
    currentPassword: passwordArgument(currentPassword, "currentPassword"),
  }).then(parseAppLockStatus);
}

/** Unlocks the app; the first unlock after a start also starts the network. */
export async function unlockApp(password: string): Promise<AppLockStatus> {
  return invoke<unknown>("app_unlock", { password: passwordArgument(password, "password") }).then(
    parseAppLockStatus,
  );
}

/** Locks the UI; everything behind it keeps running. */
export async function lockApp(): Promise<AppLockStatus> {
  return invoke<unknown>("app_lock").then(parseAppLockStatus);
}

/** Hands on every well-formed `app-lock-changed` event. */
export function listenForAppLock(onStatus: (status: AppLockStatus) => void): Promise<UnlistenFn> {
  return listen<unknown>(APP_LOCK_CHANGED_EVENT, (event) => {
    let parsed: AppLockStatus;
    try {
      parsed = parseAppLockStatus(event.payload, "App lock event");
    } catch {
      return;
    }
    onStatus(parsed);
  });
}

/**
 * Follows the lock: reads the status once and hears every event after, handing on each status
 * newer than the last one handed on (by `seq`, so a late read never undoes an event). Returns the
 * stop; nothing is handed on after it.
 */
export function followAppLock(onStatus: (status: AppLockStatus) => void): () => void {
  let stopped = false;
  let lastSeq = -1;
  let unlisten: UnlistenFn | null = null;
  const handOn = (status: AppLockStatus) => {
    if (stopped || status.seq < lastSeq) return;
    lastSeq = status.seq;
    onStatus(status);
  };
  void listenForAppLock(handOn).then(
    (stopListening) => {
      if (stopped) stopListening();
      else unlisten = stopListening;
    },
    () => undefined,
  );
  void getAppLockStatus().then(handOn, () => undefined);
  return () => {
    stopped = true;
    unlisten?.();
  };
}
