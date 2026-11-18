import { useSyncExternalStore } from "react";

import { accountStorage } from "../../shared/storage/scopedStorage";

/** The account's call-chat choice: one value for every call, absent or invalid means open. */
export const CALL_CHAT_OPEN_KEY = "hub.calls.chatOpen.v1";

/** The stored choice; storage that cannot be read answers the default, open. */
export function readCallChatOpen(): boolean {
  try {
    return accountStorage.getItem(CALL_CHAT_OPEN_KEY) !== "closed";
  } catch {
    return true;
  }
}

let state = { key: "", expanded: true, chatOpen: readCallChatOpen() };
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener); return () => { listeners.delete(listener); };
};
const snapshot = () => state;
function publish(change: Partial<typeof state>) {
  state = { ...state, ...change }; listeners.forEach(listener => listener());
}
export function setCallExpanded(key: string, expanded: boolean) { publish({ key, expanded }); }
export function useCallExpanded(key: string): boolean {
  const value = useSyncExternalStore(subscribe, snapshot, snapshot);
  return value.key !== key || value.expanded;
}

/**
 * The call's chat beside the stage. The reader's choice is one value for every call, kept under
 * the account's storage: a call they never touched opens it, and a fold by the layout (see
 * `callChatModel.ts`) does not write here.
 */
export function setCallChatOpen(open: boolean) {
  publish({ chatOpen: open });
  try {
    accountStorage.setItem(CALL_CHAT_OPEN_KEY, open ? "open" : "closed");
  } catch {
    // The choice holds for this session; the next start reads the last stored value.
  }
}
export function useCallChatOpen(): boolean {
  const value = useSyncExternalStore(subscribe, snapshot, snapshot);
  return value.chatOpen;
}

// The open Canvas owns one floating call panel. The call strip and the nav footer's voice panel
// ask it before navigating: on a Canvas the panel is the call's place, elsewhere the classic
// conversation/voice stage is.
let canvasCallOpener: (() => boolean) | null = null;

/** Registered by the Canvas call panel while it is mounted. */
export function registerCanvasCallOpener(opener: (() => boolean) | null): void {
  canvasCallOpener = opener;
}

/** Whether an open Canvas showed its call panel instead of letting the caller navigate. */
export function openCanvasCallIfActive(): boolean {
  return canvasCallOpener?.() ?? false;
}
