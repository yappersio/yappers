// Polls: the pending choice set of one card, sent after a delay or at once.
// Disposing it (the card unmounting: scrolled out of a virtualized timeline,
// another channel opened, the chat closed) sends what is still pending, so a
// multiple-choice ballot is never silently dropped.

/** One card's pending vote. */
export interface VoteDebounce {
  /** Keeps `choices` as the pending ballot and sends it after the delay. */
  schedule(choices: number): void;
  /** Sends the pending ballot now, if there is one. */
  flush(): void;
  /** Sends the pending ballot now and stops; later calls send nothing. */
  dispose(): void;
}

/** A debounce that hands the newest pending ballot to `send` after `delayMs`. */
export function createVoteDebounce(send: (choices: number) => void, delayMs: number): VoteDebounce {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pending: number | null = null;
  let disposed = false;

  function flush() {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    if (pending === null) return;
    const next = pending;
    pending = null;
    send(next);
  }

  return {
    schedule(choices) {
      if (disposed) return;
      pending = choices;
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(flush, delayMs);
    },
    flush() {
      if (!disposed) flush();
    },
    dispose() {
      if (disposed) return;
      flush();
      disposed = true;
    },
  };
}
