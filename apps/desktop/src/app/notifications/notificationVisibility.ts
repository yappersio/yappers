/** What the away window hears as the page becomes visible or hidden. */
export interface VisibilityNews {
  shown(atMs: number): void;
  hidden(atMs: number): void;
}

/**
 * Feeds the away window from `visibilitychange`; the returned disposer removes the listener, so a
 * replaced notification engine leaves none behind.
 */
export function watchNotificationVisibility(
  away: VisibilityNews,
  now: () => number = Date.now,
): () => void {
  const visibility = () => {
    if (document.visibilityState === "visible") away.shown(now());
    else away.hidden(now());
  };
  if (document.visibilityState !== "visible") away.hidden(now());
  document.addEventListener("visibilitychange", visibility);
  return () => document.removeEventListener("visibilitychange", visibility);
}
