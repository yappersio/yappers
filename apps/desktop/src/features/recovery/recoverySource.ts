// #179: the source the person chose after entering the recovery words. The choice is a session
// fact, not account data: the importer keeps it for the restore gate and the restore owner, and it
// is consumed once the path it names has started. A reload forgets it, as the app returns to its
// own recovery screen.
//
//   device — the existing restore wait: another signed-in device brings the account back.
//   friend — the existing ask-a-friend flow opens once the account is ready to ask (the backend
//            cannot ask a friend while the account is still a pending restore).
//   file   — the restore gate opens the backup picker at once; the file imports when the account
//            is back.
//   empty  — #179 "Start empty": the account enters as soon as this device is authorized, with
//            empty local data; its other devices and a friend's copy sync in later. The choice
//            is also noted for the window session, so a copy found after a reload never blocks.

export type RecoverySource = "device" | "friend" | "file" | "empty";

/** The account whose restore started empty, for the window session. */
const STARTED_EMPTY_KEY = "hub.recovery.startedEmpty.v1";

let pending: { accountId: string; source: RecoverySource } | null = null;

function sessionStorageOrNull(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

/** #179: remembers that `accountId` started empty until the window session ends. */
export function rememberStartedEmpty(accountId: string): void {
  if (accountId === "") return;
  try {
    sessionStorageOrNull()?.setItem(STARTED_EMPTY_KEY, accountId);
  } catch {
    // A blocked storage keeps the in-memory source only.
  }
}

export function startedEmptyRemembered(accountId: string): boolean {
  try {
    return sessionStorageOrNull()?.getItem(STARTED_EMPTY_KEY) === accountId;
  } catch {
    return false;
  }
}

/** A later restore of this account, or Start over, is not the empty one any more. */
export function forgetStartedEmpty(): void {
  try {
    sessionStorageOrNull()?.removeItem(STARTED_EMPTY_KEY);
  } catch {
    // Nothing was stored.
  }
}

export function setRecoverySource(accountId: string, source: RecoverySource): void {
  pending = accountId === "" ? null : { accountId, source };
  if (source === "empty") rememberStartedEmpty(accountId);
  else forgetStartedEmpty();
}

/** The source chosen for `accountId`, left for its consumer. */
export function peekRecoverySource(accountId: string): RecoverySource | null {
  return pending?.accountId === accountId ? pending.source : null;
}

/** Takes the source chosen for `accountId`: the first consumer owns it. */
export function takeRecoverySource(accountId: string): RecoverySource | null {
  if (pending?.accountId !== accountId) return null;
  const source = pending.source;
  pending = null;
  return source;
}
