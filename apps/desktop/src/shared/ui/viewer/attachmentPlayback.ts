// The one way to stop every attachment that plays or is about to: the app lock hides the app
// without unmounting it, so the players would otherwise go on behind the lock screen.

const stops = new Set<() => void>();

/** Runs `stop` when the app's attachments must fall silent; returns the removal. */
export function onStopAttachmentPlayback(stop: () => void): () => void {
  stops.add(stop);
  return () => { stops.delete(stop); };
}

export function stopAttachmentPlayback(): void {
  for (const stop of [...stops]) stop();
}
