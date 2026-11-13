// One command path for trusting (or stopping) a trusted friend, shared by the sheet and the
// inbox's Accept: friend backups are turned on first when they are off, as the old sheet did.
// The backend decides the outcome; the caller applies the returned status.

import { setBackupBuddies, setBackupFriendsEnabled, type AccountBackupStatus } from "../settings/accountStateExport";
import { backupBuddyStore } from "./backupBuddyStore";

export async function setBuddyTrust(
  accountId: string,
  peer: string,
  trusted: boolean,
  secret: string,
): Promise<AccountBackupStatus> {
  if (trusted && backupBuddyStore.getState().status?.enabled !== true) {
    await setBackupFriendsEnabled(true);
  }
  return setBackupBuddies(accountId, [peer], trusted, secret);
}
