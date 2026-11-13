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
