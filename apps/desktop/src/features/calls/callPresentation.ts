import { useSyncExternalStore } from "react";

// `largeKey`: the call shown on the large stage instead of the strip over its chat; one call
// at a time, and a new call starts as the strip.
let state = { key: "", expanded: true, largeKey: "" };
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
 * The call's size in its own place: the strip over the conversation (the default for every call),
 * or the large stage the bar's Enlarge key opens, which hides the chat until Shrink.
 */
export function setCallLarge(key: string, large: boolean) {
  publish({ largeKey: large ? key : "" });
}
export function useCallLarge(key: string): boolean {
  const value = useSyncExternalStore(subscribe, snapshot, snapshot);
  return key !== "" && value.largeKey === key;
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
