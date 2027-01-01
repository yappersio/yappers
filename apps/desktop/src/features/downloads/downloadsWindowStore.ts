// Whether the one Downloads window each shell shows is open, and the downloads it lists. The
// desktop title bar's button, the phone's shell and the sync status all open the same window.
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { createStore } from "zustand/vanilla";

import { chatLockHiddenFor, useChatLockState } from "../chatLock/chatLockStore";
import { downloadsStore, type DownloadEntry } from "./downloadsStore";

export const downloadsWindowStore = createStore<{ open: boolean }>(() => ({ open: false }));

export function openDownloadsWindow(): void {
  downloadsWindowStore.setState({ open: true });
}

export function closeDownloadsWindow(): void {
  downloadsWindowStore.setState({ open: false });
}

/** Whether an entry may be shown: not while its chat is locked and closed. */
export function downloadVisible(entry: DownloadEntry, locks: Parameters<typeof chatLockHiddenFor>[0]) {
  return !chatLockHiddenFor(locks, entry.file.kind === "dm" ? `dm:${entry.file.peerAccountId}` : `group:${entry.file.spaceId}`);
}

/** The account's listed downloads, newest state first as the store keeps them. */
export function useListedDownloads(accountId: string) {
  const locks = useChatLockState();
  return useStore(downloadsStore, useShallow((state) =>
    state.entries.filter((entry) => entry.accountId === accountId && entry.listed && downloadVisible(entry, locks))));
}
