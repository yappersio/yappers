// Relay's own header-label preference (Settings > Appearance): names while
// they fit, or icons at every width. Device-local, like the appearance
// document; an unreadable or older value falls back to names.

import { createStore } from "zustand/vanilla";

import type { NavLabelsState } from "../../theme/themePack";

const STORAGE_KEY = "hub.relay-labels.v1";

function storedValue(): NavLabelsState["value"] {
  try {
    return window.localStorage.getItem(STORAGE_KEY) === "off" ? "off" : "on";
  } catch {
    return "on";
  }
}

export const relayLabelsStore = createStore<NavLabelsState>()(() => ({ value: storedValue() }));

export function setRelayLabels(value: NavLabelsState["value"]): void {
  relayLabelsStore.setState({ value });
  try {
    window.localStorage.setItem(STORAGE_KEY, value);
  } catch {
    // A full or blocked storage forgets the choice; the session keeps it.
  }
}
