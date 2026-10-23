// What looks again at conversations after a full invalidation (one that lost track of what
// changed): a window that gathers a run of such notices into one catch-up, and a queue that works
// through the conversations a few at a time. Used by the DM summary cache and by the notification
// watchers.

/** Reads that run at once. A catch-up queues every conversation to look at again; the rest wait. */
export const CATCH_UP_READS = 2;

/** How long a run of full invalidations is gathered before one catch-up starts. */
export const CATCH_UP_DELAY_MS = 300;

/**
 * Runs `run` once, `delayMs` after the first `poke` of a run. A poke while it waits adds nothing,
 * so a run of full invalidations costs one catch-up, and a steady stream cannot hold it back.
 */
export class CoalescingTimer {
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly run: () => void,
    private readonly delayMs: number = CATCH_UP_DELAY_MS,
  ) {}

  poke(): void {
    if (this.timer !== null) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.run();
    }, this.delayMs);
  }

  /** Drops a run that waits. */
  cancel(): void {
    if (this.timer === null) return;
    clearTimeout(this.timer);
    this.timer = null;
  }
}

/**
 * The reads waiting for a turn, by key (a friend's account id, a channel). At most `limit` run at
 * once, a key waiting twice is read once, and the best-ranked waiting key goes first (equal ranks
 * keep the order they were added). Nothing starts while the queue is closed, and closing drops
 * what waits.
 */
export class CatchUpQueue {
  private readonly waiting = new Set<string>();
  private running = 0;
  private open = false;
  private dispatched = 0;

  /** `read` never rejects. A higher `rank` is read sooner. */
  constructor(
    private readonly read: (key: string) => Promise<void>,
    private readonly rank: (key: string) => number,
    private readonly limit: number = CATCH_UP_READS,
    private readonly oldestEvery: number = Infinity,
  ) {}

  setOpen(open: boolean): void {
    this.open = open;
    if (open) this.pump();
    else this.waiting.clear();
  }

  add(keys: Iterable<string>): void {
    if (!this.open) return;
    for (const key of keys) this.waiting.add(key);
    this.pump();
  }

  private pump(): void {
    while (this.open && this.running < this.limit && this.waiting.size > 0) {
      const key = this.next();
      this.waiting.delete(key);
      ++this.running;
      const settled = () => {
        --this.running;
        this.pump();
      };
      void this.read(key).then(settled, settled);
    }
  }

  private next(): string {
    // A busy foreground must still leave progress to the oldest background work.
    if (++this.dispatched % this.oldestEvery === 0) return this.waiting.values().next().value!;
    let best: string | undefined;
    let bestRank = 0;
    for (const key of this.waiting) {
      const rank = this.rank(key);
      if (best === undefined || rank > bestRank) {
        best = key;
        bestRank = rank;
      }
    }
    return best!;
  }
}
