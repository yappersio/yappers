// The one local flag that tells the next start why the data folder moved aside. "Recover data"
// sets it before the restart; the recovery offer reads it once the fresh store is open, so a
// deliberate "Start fresh" is never followed by an offer the person did not ask for. A device-local
// UI preference: it holds no account data, and a missing or unreadable value simply means no
// automatic offer (Settings > Storage still lists the old folder).

const RECOVERY_OFFER_KEY = "hub.recovery.offer.v1";
const PENDING = "pending";

/** Marks the restart as one that should offer recovery when it comes back. */
export function markRecoveryOfferPending(): void {
  try {
    window.localStorage.setItem(RECOVERY_OFFER_KEY, PENDING);
  } catch {
    // Without storage the offer is skipped; the old folder is still listed in Settings.
  }
}

/** Forget a pending offer whose restart never happened. */
export function clearRecoveryOfferPending(): void {
  try {
    window.localStorage.removeItem(RECOVERY_OFFER_KEY);
  } catch {
    // Nothing to clear.
  }
}

/** Whether a recovery offer waits, without consuming it. */
export function peekRecoveryOfferPending(): boolean {
  try {
    return window.localStorage.getItem(RECOVERY_OFFER_KEY) === PENDING;
  } catch {
    return false;
  }
}

/** Reads and clears the pending offer in one step, so it is offered at most once. */
export function takeRecoveryOfferPending(): boolean {
  const pending = peekRecoveryOfferPending();
  if (pending) clearRecoveryOfferPending();
  return pending;
}
