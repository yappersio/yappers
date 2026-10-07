import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const DM_HISTORY_SYNC_CHANGED_EVENT = "dm-history-sync-changed";

export interface DmHistoryPeerSyncStatus {
  deviceId: string;
  deviceGeneration: number;
  cursor: string;
  head: string;
  syncing: boolean;
  error: string | null;
}

export interface DmHistorySyncStatus {
  accountId: string | null;
  sessionId: number;
  running: boolean;
  peers: DmHistoryPeerSyncStatus[];
  routeError: string | null;
}

export function getDmHistorySyncStatus(): Promise<DmHistorySyncStatus> {
  return invoke<DmHistorySyncStatus>("get_dm_history_sync_status");
}

export function listenForDmHistorySyncStatus(
  onStatus: (status: DmHistorySyncStatus) => void,
): Promise<UnlistenFn> {
  return listen<DmHistorySyncStatus>(DM_HISTORY_SYNC_CHANGED_EVENT, (event) => onStatus(event.payload));
}
