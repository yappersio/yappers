// #59: what the restore owner shares with Settings: whether the account was restored from its
// recovery words on this device, the backup search's latest state, and whether "Get your backup
// from a trusted friend" is open. Only the restore owner reads the search (an installed copy's
// settings are delivered once), so Settings reads it here.

import { createStore } from "zustand/vanilla";

import type { RestoreBackupSearch } from "../../bridge/backend";
import { accountStorage } from "../../shared/storage/scopedStorage";

export const restoreAskStore = createStore<{
  accountId: string | null;
  available: boolean;
  status: RestoreBackupSearch | null;
  open: boolean;
}>(() => ({ accountId: null, available: false, status: null, open: false }));

export function openRestoreAsk() {
  restoreAskStore.setState({ open: true });
}

export function closeRestoreAsk() {
  restoreAskStore.setState({ open: false });
}

/** The account whose ask the person dismissed or finished on this device, so it never opens by itself again. */
const DISMISSED_KEY = "hub.restore.askDismissed.v1";

export function restoreAskDismissed(accountId: string): boolean {
  try {
    return accountStorage.getItem(DISMISSED_KEY) === accountId;
  } catch {
    return false;
  }
}

export function dismissRestoreAsk(accountId: string) {
  try {
    accountStorage.setItem(DISMISSED_KEY, accountId);
  } catch {
    // Without storage the ask may offer itself once more at the next start.
  }
}
