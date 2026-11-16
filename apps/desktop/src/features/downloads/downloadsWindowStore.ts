// Whether the one Downloads window each shell shows is open, and the downloads it lists. The
// desktop title bar's button, the phone's shell and the sync status all open the same window.
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { createStore } from "zustand/vanilla";

import { downloadsStore } from "./downloadsStore";

export const downloadsWindowStore = createStore<{ open: boolean }>(() => ({ open: false }));

export function openDownloadsWindow(): void {
  downloadsWindowStore.setState({ open: true });
}

export function closeDownloadsWindow(): void {
  downloadsWindowStore.setState({ open: false });
}

/** The account's listed downloads, newest state first as the store keeps them. */
export function useListedDownloads(accountId: string) {
  return useStore(downloadsStore, useShallow((state) =>
    state.entries.filter((entry) => entry.accountId === accountId && entry.listed)));
}
