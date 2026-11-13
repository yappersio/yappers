// Whether the live-share card of the voice panel is folded (#208): this device's own choice,
// kept across visits. Folded is the default; expanding writes the open state, folding removes
// it, so a device that never chose sees the compact row every time.

import { useSyncExternalStore } from "react";

const LIVE_CARD_KEY = "hub.screenShare.liveCard.v1";

export function readLiveCardCollapsed(
  storage: Pick<Storage, "getItem"> | null = safeStorage(),
): boolean {
  try {
    return storage?.getItem(LIVE_CARD_KEY) !== "open";
  } catch {
    return true;
  }
}

export function writeLiveCardCollapsed(
  collapsed: boolean,
  storage: Pick<Storage, "setItem" | "removeItem"> | null = safeStorage(),
): void {
  try {
    if (collapsed) storage?.removeItem(LIVE_CARD_KEY);
    else storage?.setItem(LIVE_CARD_KEY, "open");
  } catch {
    // A private window or blocked storage: the card still folds for this visit.
  }
}

function safeStorage(): Storage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

type Stored = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export interface LiveCardStore {
  getCollapsed(): boolean;
  subscribe(listener: () => void): () => void;
  setCollapsed(collapsed: boolean): void;
  toggle(): void;
}

/** The card's fold, shared by the panel's card and the control row's share button. */
export function createLiveCardStore(storage: Stored | null = safeStorage()): LiveCardStore {
  let collapsed = readLiveCardCollapsed(storage);
  const listeners = new Set<() => void>();
  const setCollapsed = (next: boolean) => {
    if (next === collapsed) return;
    collapsed = next;
    writeLiveCardCollapsed(next, storage);
    for (const listener of [...listeners]) listener();
  };
  return {
    getCollapsed: () => collapsed,
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    setCollapsed,
    toggle: () => setCollapsed(!collapsed),
  };
}

export const liveCardStore = createLiveCardStore();

const subscribe = liveCardStore.subscribe;
const getCollapsed = liveCardStore.getCollapsed;

export function useLiveCardCollapsed(): { collapsed: boolean; toggle(): void } {
  const collapsed = useSyncExternalStore(subscribe, getCollapsed, getCollapsed);
  return { collapsed, toggle: liveCardStore.toggle };
}
