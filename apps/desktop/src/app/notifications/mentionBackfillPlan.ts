import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { channelListKnown } from "./inboxSpaceBaselines";

/** One bounded catch-up per run/full invalidation; live looks own ordinary arrivals. */
export interface BackfillChannel {
  key: string;
  unread: number;
  liveVersion: number;
  pending?: boolean;
  unresolved?: boolean;
}
/**
 * The text channels of every list with rows. A list being refetched (as after each incoming
 * message) keeps its rows and counts, so the plan neither forgets nor re-reads its channels.
 */
export function backfillChannels(
  entries: readonly ScopedQueryEntry[],
  unresolved: ReadonlySet<string>,
  look: (key: string) => { version: number; pending: number },
): BackfillChannel[] {
  const channels: BackfillChannel[] = [];
  for (const entry of entries) {
    if (entry.kind !== "channels" || !channelListKnown(entry)) continue;
    for (const channel of entry.channels) {
      if (channel.channelType !== "text" && channel.channelType !== "forum") continue;
      const key = `${entry.spaceId}/${channel.channelId}`;
      const activity = look(key);
      channels.push({
        key,
        unread: channel.unreadCount,
        liveVersion: activity.version,
        pending: activity.pending > 0,
        unresolved: unresolved.has(key),
      });
    }
  }
  return channels;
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
