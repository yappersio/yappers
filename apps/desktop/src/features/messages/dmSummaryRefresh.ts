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
  private active = false;
  private pending = false;
  private repeat = false;
  private pass = 0;
  private remaining = new Set<string>();
  constructor(private readonly freshness: SummaryFreshness, private readonly reads: CatchUpQueue,
    private readonly cached: () => readonly string[], private readonly visible: () => readonly string[],
    private readonly recent: () => readonly string[] = () => []) {
    this.everything = new CoalescingTimer(() => {
      const priority = [...new Set([...this.visible(), ...this.recent()])];
      if (this.pending && !this.active) {
        this.pending = false; this.active = true; ++this.pass;
        this.remaining = new Set(this.cached());
        this.freshness.markAll();
        this.reads.add([...priority, ...this.remaining]);
        if (this.remaining.size === 0) this.active = false;
      } else this.reads.add(priority);
    });
  }
  readToken(): number { return this.pass; }
  foreground(peers: readonly string[]): void {
    // A row revealed after a notice must not inherit the stable background pass's freshness.
    if (this.repeat || this.pending) for (const peer of peers) this.freshness.mark(peer);
    this.reads.add(peers);
  }
  finished(peer: string, token: number): void {
    if (!this.active || token !== this.pass) return;
    this.remaining.delete(peer);
    if (this.remaining.size !== 0) return;
    this.active = false;
    if (this.repeat) {
      this.repeat = false; this.pending = true;
      this.freshness.markAll(); this.everything.poke();
    }
  }
  full(cause: FullCause | null): void {
    if (cause === "command") {
      const rows = this.visible();
      for (const peer of rows) this.freshness.mark(peer);
      this.reads.add(rows); return;
    }
    if (!this.active && !this.pending) { this.freshness.markAll(); this.pending = true; }
    else if (this.active) this.repeat = true;
    // New notices do not invalidate and restart a background pass already draining.
    for (const peer of new Set([...this.visible(), ...this.recent()])) this.freshness.mark(peer);
    this.everything.poke();
  }
  cancel(): void {
    if (this.repeat) this.freshness.markAll();
    this.everything.cancel(); ++this.pass;
    this.active = this.pending = this.repeat = false; this.remaining.clear();
  }
}

export function recentSummaryPeers(entries: Readonly<Record<string, { updatedAt: number | null }>>, count = 32): string[] {
  return Object.keys(entries).sort((a, b) => (entries[b]?.updatedAt ?? 0) - (entries[a]?.updatedAt ?? 0)).slice(0, count);
}
