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

export type RecoverySource = "device" | "friend" | "file";

let pending: { accountId: string; source: RecoverySource } | null = null;

export function setRecoverySource(accountId: string, source: RecoverySource): void {
  pending = accountId === "" ? null : { accountId, source };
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
