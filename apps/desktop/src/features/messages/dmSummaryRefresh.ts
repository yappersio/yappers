/** DM reads that run at once. A full notice queues every DM to look at again; the rest wait. */
export const SUMMARY_READS = 2;

/**
 * Which cached DM summaries are known to be current. Every change notice moves one clock: a
 * conversation notice marks that DM, a full notice (it names no conversation) marks all of them.
 * A summary is current only when the read that produced it began after the last notice that could
 * have touched it, so a read already running when a notice came never counts, and coming back to a
 * screen cannot keep a summary read before a full notice.
 */
export class SummaryFreshness {
  private clock = 0;
  private allAt = 0;
  private readonly markedAt = new Map<string, number>();
  private readonly readAt = new Map<string, number>();

  /** A full notice: any summary may have changed. */
  markAll(): void {
    this.allAt = ++this.clock;
  }

  /** A notice for one conversation. */
  mark(peerAccountId: string): void {
    this.markedAt.set(peerAccountId, ++this.clock);
  }

  /** The clock a read starts at; hand it back to `finish` when the read is answered. */
  begin(): number {
    return this.clock;
  }

  /** The read that began at `startedAt` was answered. */
  finish(peerAccountId: string, startedAt: number): void {
    this.readAt.set(peerAccountId, Math.max(this.readAt.get(peerAccountId) ?? 0, startedAt));
    if ((this.markedAt.get(peerAccountId) ?? 0) <= startedAt) this.markedAt.delete(peerAccountId);
  }

  /** False while a notice came after the read that produced the summary began. */
  isCurrent(peerAccountId: string): boolean {
    const readAt = this.readAt.get(peerAccountId) ?? 0;
    return readAt >= this.allAt && readAt >= (this.markedAt.get(peerAccountId) ?? 0);
  }

  forget(peerAccountId: string): void {
    this.markedAt.delete(peerAccountId);
    this.readAt.delete(peerAccountId);
  }

  reset(): void {
    this.clock = 0;
    this.allAt = 0;
    this.markedAt.clear();
    this.readAt.clear();
  }
}

/**
 * The DM reads waiting for a turn (the summary cache's, and the notification watcher's after a
 * full notice). At most `limit` run at once, a DM waiting twice is read once, and the best-ranked
 * waiting DM goes first (equal ranks keep the order they were added). Nothing starts while the
 * queue is closed, and closing drops what waits.
 */
export class SummaryReadQueue {
  private readonly waiting = new Set<string>();
  private running = 0;
  private open = false;

  /** `read` never rejects. A higher `rank` is read sooner. */
  constructor(
    private readonly read: (peerAccountId: string) => Promise<void>,
    private readonly rank: (peerAccountId: string) => number,
    private readonly limit: number = SUMMARY_READS,
  ) {}

  setOpen(open: boolean): void {
    this.open = open;
    if (open) this.pump();
    else this.waiting.clear();
  }

  add(peerAccountIds: Iterable<string>): void {
    if (!this.open) return;
    for (const peerAccountId of peerAccountIds) this.waiting.add(peerAccountId);
    this.pump();
  }

  private pump(): void {
    while (this.open && this.running < this.limit && this.waiting.size > 0) {
      const peerAccountId = this.next();
      this.waiting.delete(peerAccountId);
      ++this.running;
      const settled = () => {
        --this.running;
        this.pump();
      };
      void this.read(peerAccountId).then(settled, settled);
    }
  }

  private next(): string {
    let best: string | undefined;
    let bestRank = 0;
    for (const peerAccountId of this.waiting) {
      const rank = this.rank(peerAccountId);
      if (best === undefined || rank > bestRank) {
        best = peerAccountId;
        bestRank = rank;
      }
    }
    return best!;
  }
}
