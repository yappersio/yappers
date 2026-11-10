import { useSyncExternalStore } from "react";

let state = { key: "", expanded: true, chatKey: "", chatOpen: true };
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

/** The call's chat beside the stage; a call the reader has not folded keeps it open. */
export function setCallChatOpen(key: string, open: boolean) {
  publish({ chatKey: key, chatOpen: open });
}
export function useCallChatOpen(key: string): boolean {
  const value = useSyncExternalStore(subscribe, snapshot, snapshot);
  return value.chatKey !== key || value.chatOpen;
}
