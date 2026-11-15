// The account-scoped sync status every logo and popover reads. One read on
// mount and one event subscription; the host sends `sync-status-changed` on
// change, at most once a second, so nothing here polls.
import { createStore } from "zustand/vanilla";

import {
  listenSyncStatusChanged,
  readSyncStatus,
  type SyncStatus,
} from "../../bridge/syncStatusBridge";

export interface SyncStatusState {
  accountId: string | null;
  status: SyncStatus | null;
  /** A read failed; the last good status stays until the next event. */
  failed: boolean;
}

export const syncStatusStore = createStore<SyncStatusState>(() => ({
  accountId: null,
  status: null,
  failed: false,
}));

let generation = 0;
let revision = 0;

/** Drops another account's status and any read still in flight. */
export function activateSyncStatus(accountId: string | null): void {
  generation += 1;
  revision += 1;
  syncStatusStore.setState({ accountId, status: null, failed: false });
}

/** Applies one status only for the account it names and the current reader. */
export function applySyncStatus(status: SyncStatus): void {
  const state = syncStatusStore.getState();
  if (state.accountId !== status.accountId) return;
  if (state.status !== null && state.status.sessionId !== status.sessionId) return;
  // An event is newer than any read already in flight: its result must not land after this.
  revision += 1;
  syncStatusStore.setState({ status, failed: false });
}

/** Reads the status now; a late answer for another account or reader is dropped. */
export async function refreshSyncStatus(): Promise<void> {
  const state = syncStatusStore.getState();
  if (state.accountId === null) return;
  const run = generation;
  const accountId = state.accountId;
  const stamp = ++revision;
  try {
    const status = await readSyncStatus();
    if (run !== generation || stamp !== revision) return;
    if (syncStatusStore.getState().accountId !== accountId) return;
    applySyncStatus(status);
  } catch {
    if (run === generation && stamp === revision) {
      syncStatusStore.setState({ failed: true });
    }
  }
}

/**
 * Binds the store to `accountId` and returns its release: the event listener
 * and a first read happen now, and both stop with the shell.
 */
export function startSyncStatus(accountId: string): () => void {
  activateSyncStatus(accountId);
  let stopped = false;
  let unlisten: (() => void) | null = null;
  void listenSyncStatusChanged((status) => {
    if (!stopped) applySyncStatus(status);
  }).then(
    (stop) => {
      if (stopped) stop();
      else unlisten = stop;
    },
    () => undefined,
  );
  void refreshSyncStatus();
  return () => {
    if (stopped) return;
    stopped = true;
    unlisten?.();
    unlisten = null;
    activateSyncStatus(null);
  };
}
