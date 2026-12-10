import { useSyncExternalStore } from "react";

/** Below this width the app bar moves its least important tool into a menu rather than wrapping. */
export const NARROW_PHONE_QUERY = "(max-width: 359px)";

function subscribe(listener: () => void): () => void {
  const query = window.matchMedia(NARROW_PHONE_QUERY);
  query.addEventListener("change", listener);
  return () => query.removeEventListener("change", listener);
}

export function useNarrowPhone(): boolean {
  return useSyncExternalStore(subscribe, () => window.matchMedia(NARROW_PHONE_QUERY).matches, () => false);
}
