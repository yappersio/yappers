// The one local flag that tells the next start why the data folder moved aside. "Recover data"
// sets it before the restart; the offer keeps it while the account is uninitialized, so closing the
// screen does not lose the only way back. It clears once the account exists or the job ends
// completed or skipped, and a deliberate "Start fresh" never sets it. Kept in the open
// account's storage; it holds no account data, and a missing or unreadable value simply means no
// automatic offer (Settings > Storage still lists the old folder).

import { accountStorage } from "../shared/storage/scopedStorage";

const RECOVERY_OFFER_KEY = "hub.recovery.offer.v1";
const PENDING = "pending";

/** Marks the restart as one that should offer recovery when it comes back. */
export function markRecoveryOfferPending(): void {
  try {
    accountStorage.setItem(RECOVERY_OFFER_KEY, PENDING);
  } catch {
    // Without storage the offer is skipped; the old folder is still listed in Settings.
  }
}

/** Forget a pending offer whose restart never happened. */
export function clearRecoveryOfferPending(): void {
  try {
    accountStorage.removeItem(RECOVERY_OFFER_KEY);
  } catch {
    // Nothing to clear.
  }
}

/** Whether a recovery offer waits. Opening the offer never consumes it. */
export function peekRecoveryOfferPending(): boolean {
  try {
    return accountStorage.getItem(RECOVERY_OFFER_KEY) === PENDING;
  } catch {
    return false;
  }
}
