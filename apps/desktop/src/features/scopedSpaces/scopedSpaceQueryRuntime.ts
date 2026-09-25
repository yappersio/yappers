// Shared plumbing for every scoped query-store fetch action (ADR 0055 plan
// slice S7b2a): the entry keys each resource kind is cached under, and the
// request-generation guard that keeps a late response from overwriting
// newer data (the frontend rule "Every async operation that can outlive selection
// carries target identity and request generation. Late responses cannot
// mutate a new target."). Mirrors the generation-guard idiom
// `features/spaces/SpaceQueryAdapter.ts`'s own `performLoad` already uses
// (capture a generation before awaiting, write the in-flight marker, only
// apply the result if the entry's generation has not moved on) without that
// file's own query-coalescing flight queue -- no component yet dispatches
// concurrent fetches for the same key that would need coalescing.

import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

let requestGenerationCounter = 0;

/**
 * A single process-wide counter shared by every entry key: fetch actions
 * only ever need generation values to be unique and increasing, never
 * per-key sequential, so one counter serves every resource kind.
 */
export function nextRequestGeneration(): number {
  requestGenerationCounter += 1;
  return requestGenerationCounter;
}

/** True when `key`'s current entry still carries the generation a fetch captured before it awaited its bridge call -- i.e. nothing newer has since started (or finished) for that same key. */
export function isLatestGeneration(
  store: ScopedSpaceQueryStore,
  key: string,
  generation: number,
): boolean {
  return store.getState().entries[key]?.requestGeneration === generation;
}

export const SCOPED_SPACE_LIST_KEY = "spaceList";

export function scopedChannelsKey(spaceId: string): string {
  return `channels:${spaceId}`;
}

export function scopedMembersKey(spaceId: string): string {
  return `members:${spaceId}`;
}

export function scopedJoinRequestsKey(spaceId: string): string {
  return `joinRequests:${spaceId}`;
}

export function scopedModerationKey(spaceId: string): string {
  return `moderation:${spaceId}`;
}

export function scopedRolesKey(spaceId: string): string {
  return `roles:${spaceId}`;
}

export function scopedChannelAccessKey(spaceId: string, channelId: string): string {
  return `channelAccess:${spaceId}:${channelId}`;
}

export function scopedVoiceParticipantsKey(spaceId: string, channelId: string): string {
  return `voiceParticipants:${spaceId}:${channelId}`;
}

export function scopedChannelMessagesKey(spaceId: string, channelId: string): string {
  return `messages:${spaceId}:${channelId}`;
}
