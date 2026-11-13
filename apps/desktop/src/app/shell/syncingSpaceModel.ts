// A Space this device is still fetching (ADR 0055 decision 63, 0.0.1 test #75), in words.
// Pure: the name it shows (its backup's, or the stand-in), the lead fact a Space peek shows for
// it, and the facts its status says after its state -- when this device last tried to reach a
// member there, and how many members can share it. Nothing here is a timer: the caller passes
// the clock.

import type {
  ScopedSpaceSummary,
  ScopedSyncingSpace,
  ScopedSyncingState,
} from "../../bridge/scopedSpacesBridge";
import { lastSeenAgo } from "../../shared/presence/personPresence";

export interface SyncingSpaceText {
  lastTried(ago: string): string;
  lastTriedNow: string;
  notTried: string;
  members(count: number, formatted: string): string;
}

/** The name a Space being fetched shows: the one its backup gave it, or `standIn`. */
export function syncingSpaceName(entry: Pick<ScopedSyncingSpace, "name">, standIn: string): string {
  return entry.name ?? standIn;
}

/**
 * Whether the Space scene must show the status layout rather than its channel screens: it is a
 * syncing entry, or its summary promises channels this device's channel read did not produce
 * (the joined-but-not-yet-synced case, 0.0.1 test #186). A Space with no channels and no promise
 * of any is a genuine empty Space.
 */
export function spaceStillSyncing(
  syncing: Pick<ScopedSyncingSpace, "spaceId"> | null,
  space: Pick<ScopedSpaceSummary, "isMember" | "channelCount"> | null,
  channelListEmpty: boolean,
): boolean {
  if (syncing !== null) return true;
  return channelListEmpty && space !== null && space.isMember && space.channelCount > 0;
}

/** A Space peek's lead fact: the channel count, or how a Space being fetched is getting on. */
export function peekLeadFact(
  item: { syncing: ScopedSyncingState | null; channelCount: number },
  channels: (count: number) => string,
  syncing: Readonly<Record<ScopedSyncingState, string>>,
): string {
  return item.syncing === null ? channels(item.channelCount) : syncing[item.syncing];
}

const relativeTimes = new Map<string, Intl.RelativeTimeFormat>();

function agoText(nowMs: number, atMs: number, locale: string, text: SyncingSpaceText): string {
  const ago = lastSeenAgo(nowMs, atMs);
  if (ago === "now") return text.lastTriedNow;
  let format = relativeTimes.get(locale);
  if (format === undefined) {
    format = new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "long" });
    relativeTimes.set(locale, format);
  }
  return text.lastTried(format.format(-ago.value, ago.unit));
}

/**
 * The facts a Space being fetched states after its state at `nowMs`: none while it syncs;
 * otherwise when it was last tried and how many members can share it.
 */
export function syncingSpaceDetails(
  entry: Pick<ScopedSyncingSpace, "state" | "lastAttemptMs" | "knownMembers">,
  nowMs: number,
  locale: string,
  text: SyncingSpaceText,
): string[] {
  if (entry.state === "connecting") return [];
  const tried = entry.lastAttemptMs === null
    ? text.notTried
    : agoText(nowMs, Math.min(entry.lastAttemptMs, nowMs), locale, text);
  const members = text.members(entry.knownMembers, new Intl.NumberFormat(locale).format(entry.knownMembers));
  return [tried, members];
}
