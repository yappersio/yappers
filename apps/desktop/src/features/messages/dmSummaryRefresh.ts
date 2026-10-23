import type { FullCause } from "../../bridge/stateEvents";
import { CoalescingTimer, type CatchUpQueue } from "./catchUpQueue";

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
 * What a full invalidation asks of the summary cache, by its cause. After a command (nothing came
 * in from outside) only the rows a screen asked for lately are read again. After an overflow or a
 * lag any summary may be behind: all are marked at once, so no screen keeps one read before the
 * notice, and one catch-up reads them (visible and newest first) when a run of notices is over.
 */
export class SummaryCatchUp {
  private readonly everything: CoalescingTimer;

  constructor(
    private readonly freshness: SummaryFreshness,
    private readonly reads: CatchUpQueue,
    /** Every cached summary's DM. */
    cached: () => readonly string[],
    /** The DMs whose rows a screen asked for lately. */
    private readonly visible: () => readonly string[],
  ) {
    this.everything = new CoalescingTimer(() => reads.add(cached()));
  }

  full(cause: FullCause | null): void {
    if (cause === "command") {
      const rows = this.visible();
      for (const peerAccountId of rows) this.freshness.mark(peerAccountId);
      this.reads.add(rows);
      return;
    }
    this.freshness.markAll();
    this.everything.poke();
  }

  cancel(): void {
    this.everything.cancel();
  }
}
