// Relay's own header-label preference (Settings > Appearance): names while
// they fit, or icons at every width. Device-local, like the appearance
// document; an unreadable or older value falls back to names. A change is a
// preview until the shared Appearance bar keeps it; Cancel restores the
// committed value.

import { createStore } from "zustand/vanilla";

import type { AppearancePreview, NavLabelsState } from "../../theme/themePack";
import { accountStorage } from "../../storage/scopedStorage";

const STORAGE_KEY = "hub.relay-labels.v1";

export type RelayLabels = NavLabelsState["value"];

interface RelayLabelsState extends NavLabelsState {
  /** The persisted value. */
  committed: RelayLabels;
  /** The value on screen until the Appearance bar keeps or cancels it; null when committed. */
  preview: RelayLabels | null;
}

function storedValue(): RelayLabels {
  try {
    return accountStorage.getItem(STORAGE_KEY) === "off" ? "off" : "on";
  } catch {
    return "on";
  }
}

function writeStored(value: RelayLabels): void {
  try {
    accountStorage.setItem(STORAGE_KEY, value);
  } catch {
    // A full or blocked storage forgets the choice; the session keeps it.
  }
}

function initialState(): RelayLabelsState {
  const value = storedValue();
  return { value, committed: value, preview: null };
}

export const relayLabelsStore = createStore<RelayLabelsState>()(initialState);

/** Shows `value` on screen while the Appearance bar is open; nothing is written yet. */
export function previewRelayLabels(value: RelayLabels): void {
  relayLabelsStore.setState({ value, preview: value });
}

/** Keeps the previewed value: writes it, then makes it the committed value. */
export function commitRelayLabelsPreview(): void {
  const { preview } = relayLabelsStore.getState();
  if (preview === null) return;
  writeStored(preview);
  relayLabelsStore.setState({ value: preview, committed: preview, preview: null });
}

/** Cancels the preview: the switch and the header return to the committed value. */
export function rollbackRelayLabelsPreview(): void {
  const { committed, preview } = relayLabelsStore.getState();
  if (preview === null) return;
  relayLabelsStore.setState({ value: committed, preview: null });
}

/** Commits immediately, for a preview harness or a caller outside the settings page. */
export function setRelayLabels(value: RelayLabels): void {
  writeStored(value);
  relayLabelsStore.setState({ value, committed: value, preview: null });
}

/** Relay's hook into the shared Appearance preview bar. */
export const relayLabelsPreview: AppearancePreview = {
  subscribe: (listener) => relayLabelsStore.subscribe(listener),
  isPending: () => relayLabelsStore.getState().preview !== null,
  commit: commitRelayLabelsPreview,
  rollback: rollbackRelayLabelsPreview,
  reset: () => setRelayLabels("on"),
};
