/** One bounded catch-up per run/full invalidation; live looks own ordinary arrivals. */
export interface BackfillChannel {
  key: string;
  unread: number;
  liveVersion: number;
  pending?: boolean;
  unresolved?: boolean;
}
export class MentionBackfillPlan {
  private observed = new Map<string, { unread: number; liveVersion: number }>();
  deferred = false;
  constructor(private readonly initialVersion = 0) {}
  reset() {
    this.observed.clear();
  }
  pass(channels: readonly BackfillChannel[]): { backfill: string[]; markers: string[] } {
    const current = new Set(channels.map((channel) => channel.key));
    for (const key of this.observed.keys()) if (!current.has(key)) this.observed.delete(key);
    const backfill: string[] = [],
      markers: string[] = [];
    let admitted = 0;
    this.deferred = false;
    for (const channel of channels) {
      if (channel.pending) continue;
      const before = this.observed.get(channel.key);
      const live = channel.liveVersion > (before?.liveVersion ?? this.initialVersion);
      const catchUp = channel.unread > 0 && (!before || (channel.unread > before.unread && !live));
      const marker = channel.unresolved && (!before || channel.unread < before.unread);
      if (catchUp || marker) {
        if (admitted === 10) {
          this.deferred = true;
          continue;
        }
        admitted++;
        if (catchUp) backfill.push(channel.key);
        if (marker) markers.push(channel.key);
      }
      this.observed.set(channel.key, { unread: channel.unread, liveVersion: channel.liveVersion });
    }
    return { backfill, markers };
  }
}
