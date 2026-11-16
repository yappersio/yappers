// The sync status hooks both shells read: the account's status, and the logo's quiet state.
import { useEffect } from "react";
import { useStore } from "zustand";

import { syncLogoState } from "./syncStatusModel";
import { startSyncStatus, syncStatusStore } from "./syncStatusStore";

/** The account's status and whether its last read failed; another account's status reads as none. */
export function useAccountSyncStatus(accountId: string) {
  const status = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.status : null);
  const failed = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.failed : false);
  return { status, failed };
}

/** Starts the account's status while mounted and answers the logo's state. */
export function useSyncLogo(accountId: string) {
  useEffect(() => startSyncStatus(accountId), [accountId]);
  const { status, failed } = useAccountSyncStatus(accountId);
  return syncLogoState(status, failed);
}
