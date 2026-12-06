// A reaction toggle on a thread message, shown at once in an open thread panel. The channel's own
// page cache is patched by `setScopedReactionAction`; a thread panel reads its messages through
// its own read (`useThreadMessages`), so the toggle is announced here and the panel lays it over
// what it holds until its next read (which comes from the backend's own change event) replaces it.

export interface ThreadReactionPatch {
  spaceId: string;
  channelId: string;
  messageId: string;
  emoji: string;
  /** Whether the reader's reaction with `emoji` is now present. */
  present: boolean;
}

const listeners = new Set<(patch: ThreadReactionPatch) => void>();

export function announceThreadReaction(patch: ThreadReactionPatch): void {
  for (const listener of [...listeners]) listener(patch);
}

/** Calls `listener` for each announced toggle until the returned stop. */
export function listenThreadReactions(listener: (patch: ThreadReactionPatch) => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
