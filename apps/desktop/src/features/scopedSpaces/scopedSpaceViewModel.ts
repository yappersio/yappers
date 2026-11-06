// Small pure view-model helpers shared by the scoped Space rail, channel
// sidebar, timeline and message rows (ADR 0055 plan slice S7b2b): list
// loading/empty/error/ready phase resolution, channel-category grouping,
// unread-count ceiling display, chronological message ordering and the
// interim account-id-prefix author label. No React, no store or bridge
// imports -- everything here is a plain function over already-fetched data,
// so it is testable without mocking anything.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
} from "../../bridge/scopedSpacesBridge";
import type { ScopedQueryStatus } from "./scopedSpaceQueryStore";

/**
 * Mirrors `MAX_SCOPED_CHANNEL_UNREAD_COUNT` in
 * `crates/hub-app/src/scoped_room/projection.rs`: once a channel's unread
 * count reaches this many, the backend stops counting further messages and
 * keeps returning this exact value, so the client must render it as a
 * ceiling ("100+") rather than an exact count.
 */
export const SCOPED_CHANNEL_UNREAD_COUNT_CAP = 100;

export type ScopedListPhase = "loading" | "error" | "empty" | "ready";

/**
 * Resolves which of the "Every UI slice checks" states
 * (`.archive/frontend/00-index.md`) a list-shaped query entry is currently
 * in, from just its status/error and how many items it produced. Shared by
 * the Space rail, channel sidebar and channel timeline so the three lists
 * agree on the same loading/empty/error/ready boundaries. A `"ready"` entry
 * whose `status` is still `"error"` (a background refresh failed but kept
 * its prior data) is deliberately still `"ready"` here -- the caller renders
 * the retained list plus its own degraded notice from `entry.errorCode`,
 * matching every other scoped query's "retain prior data, surface the error
 * code" rule.
 */
export function scopedListPhase(
  entry: { status: ScopedQueryStatus; errorCode: string | null } | null,
  itemCount: number,
): ScopedListPhase {
  if (entry === null) return "loading";
  if (itemCount === 0 && (entry.status === "loading" || entry.status === "idle")) {
    return "loading";
  }
  if (itemCount === 0 && entry.status === "error") return "error";
  if (itemCount === 0) return "empty";
  return "ready";
}

export interface ScopedChannelGroup {
  category: ScopedCategorySummary | null;
  channels: ScopedChannelSummary[];
}

/**
 * Groups channels under their categories in the order the backend returned
 * `categories`, with the uncategorised group first (brief: "uncategorised
 * first"). A channel whose `categoryId` does not match any returned
 * category (which the backend should never send, but this is untrusted
 * wire data) still appears, folded into the uncategorised group, rather
 * than silently disappearing. A category with no channels in it is drawn only for
 * a reader who manages channels (`showEmptyCategories`, 0.0.1 test #38), who
 * creates or drops channels there; anyone else sees no empty category.
 */
export function groupScopedChannels(
  channels: readonly ScopedChannelSummary[],
  categories: readonly ScopedCategorySummary[],
  showEmptyCategories = false,
): ScopedChannelGroup[] {
  const placed = new Set<string>();
  const uncategorised = channels.filter((channel) => {
    if (channel.categoryId !== null) return false;
    placed.add(channel.channelId);
    return true;
  });
  const categoryGroups = categories.map((category) => {
    const members = channels.filter(
      (channel) => channel.categoryId === category.categoryId,
    );
    for (const channel of members) placed.add(channel.channelId);
    return { category, channels: members };
  });
  const orphaned = channels.filter((channel) => !placed.has(channel.channelId));

  const groups: ScopedChannelGroup[] = [];
  const leading = [...uncategorised, ...orphaned];
  if (leading.length > 0) groups.push({ category: null, channels: leading });
  for (const group of categoryGroups) {
    if (group.channels.length > 0 || showEmptyCategories) groups.push(group);
  }
  return groups;
}

/** Formats a channel's unread count as an exact locale-formatted number, or `"{cap}+"` once it has saturated the backend's own counting cap. */
export function scopedUnreadDisplay(count: number, localeTag: string): string {
  const bounded = Math.min(count, SCOPED_CHANNEL_UNREAD_COUNT_CAP);
  const exact = new Intl.NumberFormat(localeTag).format(bounded);
  return count >= SCOPED_CHANNEL_UNREAD_COUNT_CAP ? `${exact}+` : exact;
}

/**
 * The unread messages a folded category hides (test round 1, T40): the sum over
 * its channels other than the open one, whose messages the reader is reading.
 * A voice channel carries no messages, so its count is 0 as the backend states
 * it; it is summed all the same rather than assumed.
 */
export function scopedGroupUnreadCount(
  channels: readonly Pick<ScopedChannelSummary, "channelId" | "unreadCount">[],
  activeChannelId: string | null,
): number {
  return channels.reduce(
    (total, channel) => (channel.channelId === activeChannelId ? total : total + channel.unreadCount),
    0,
  );
}

/** Reorders a newest-first message page (the store's own order) into chronological, oldest-first reading order for the timeline. */
export function chronologicalScopedMessages(
  messages: readonly ScopedMessage[],
): ScopedMessage[] {
  return [...messages].reverse();
}

/** Interim author display until profiles are wired up: the leading hex chars of the author's account id. */
export function scopedAccountIdPrefix(accountId: string): string {
  return accountId.slice(0, 12);
}
