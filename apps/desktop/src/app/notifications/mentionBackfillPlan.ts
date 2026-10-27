/** One bounded catch-up per run/full invalidation; live looks own ordinary arrivals. */
export interface BackfillChannel {
  key: string;
  unread: number;
  liveVersion: number;
  pending?: boolean;
}
export class MentionBackfillPlan {
  private observed = new Map<string, { unread: number; liveVersion: number }>();
  constructor(private readonly initialVersion = 0) {}
  reset() {
    this.observed.clear();
  }
  pass(channels: readonly BackfillChannel[]): { backfill: string[]; markers: string[] } {
    const backfill: string[] = [],
      markers: string[] = [];
    for (const channel of channels) {
      if (channel.pending) continue;
      const before = this.observed.get(channel.key);
      const live = channel.liveVersion > (before?.liveVersion ?? this.initialVersion);
      if (channel.unread > 0 && (!before || (channel.unread > before.unread && !live))) {
        if (backfill.length < 10) backfill.push(channel.key);
      }
      if (!before || channel.unread < before.unread) markers.push(channel.key);
      this.observed.set(channel.key, { unread: channel.unread, liveVersion: channel.liveVersion });
    }
    const admitted = new Set(backfill);
    return {
      backfill,
      markers: markers.filter((key) => {
        if (admitted.has(key)) return true;
        if (admitted.size >= 10) return false;
        admitted.add(key);
        return true;
      }),
    };
  }
}
