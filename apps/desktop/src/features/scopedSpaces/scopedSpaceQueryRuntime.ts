// Shared plumbing for every scoped query-store fetch action (ADR 0055 plan
// slice S7b2a): the entry keys each resource kind is cached under, and the
// request-generation guard that keeps a late response from overwriting
// newer data (the frontend rule "Every async operation that can outlive selection
// carries target identity and request generation. Late responses cannot
// mutate a new target."). Mirrors the generation-guard idiom
// `features/spaces/SpaceQueryAdapter.ts`'s own `performLoad` already uses
// (capture a generation before awaiting, write the in-flight marker, only
// apply the result if the entry's generation has not moved on). Loads that
// every event can start (a channel's page, the channel list) also coalesce
// (`coalesceLoad`, MC3 finding F1-a): one in flight per key, plus one
// trailing load for whatever asked meanwhile, instead of superseding.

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

interface Flight {
  promise: Promise<void>;
  /** Something asked for this key while the load ran: one more load follows. */
  again: boolean;
}

const flights = new WeakMap<ScopedSpaceQueryStore, Map<string, Flight>>();
/** When each key's last load finished, for the minimum gap between loads of one key. */
const lastFinished = new WeakMap<ScopedSpaceQueryStore, Map<string, number>>();
/** F2: a burst of invalidations reads one key at most this often. */
export const SCOPED_LOAD_MIN_GAP_MS = 200;

function finishedAt(store: ScopedSpaceQueryStore, key: string): number | undefined {
  return lastFinished.get(store)?.get(key);
}

function markFinished(store: ScopedSpaceQueryStore, key: string, at: number): void {
  let perStore = lastFinished.get(store);
  if (perStore === undefined) {
    perStore = new Map();
    lastFinished.set(store, perStore);
  }
  perStore.set(key, at);
}

/**
 * Runs `load` for `key` unless one is already in flight: then it only asks
 * for one trailing run after it and returns the flight's promise, which
 * settles once that trailing run is done. So a stream of events costs at
 * most two loads per key, every finished load is applied, and the last one
 * started after the last event.
 */
export function coalesceLoad(store: ScopedSpaceQueryStore, key: string, load: () => Promise<void>): Promise<void> {
  let perStore = flights.get(store);
  if (perStore === undefined) {
    perStore = new Map();
    flights.set(store, perStore);
  }
  const running = perStore.get(key);
  if (running !== undefined) {
    running.again = true;
    return running.promise;
  }
  const flight: Flight = { promise: Promise.resolve(), again: false };
  const table = perStore;
  flight.promise = (async () => {
    try {
      let trailing = false;
      do {
        flight.again = false;
        // F2: the first load of a burst starts at once; the trailing one waits out the gap.
        if (trailing && key.startsWith("messages:")) {
          const finished = finishedAt(store, key);
          if (finished !== undefined) {
            const wait = SCOPED_LOAD_MIN_GAP_MS - (Date.now() - finished);
            if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
          }
        }
        await load();
        markFinished(store, key, Date.now());
        trailing = true;
      } while (flight.again);
    } finally {
      table.delete(key);
    }
  })();
  table.set(key, flight);
  return flight.promise;
}

/**
 * The load in flight for `key`, if any, to wait for without asking for another run (a reader that
 * only looks at what that load brings, `readNewestScopedMessages`).
 */
export function flightOf(store: ScopedSpaceQueryStore, key: string): Promise<void> | null {
  return flights.get(store)?.get(key)?.promise ?? null;
}

/** Whether a load for `key` is in flight (tests, the trace). */
export function loadInFlight(store: ScopedSpaceQueryStore, key: string): boolean {
  return flights.get(store)?.has(key) === true;
}

export const SCOPED_SPACE_LIST_KEY = "spaceList";
export const SCOPED_SPACES_DASHBOARD_KEY = "spacesDashboard";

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

export function scopedChannelPermissionsKey(spaceId: string, channelId: string): string {
  return `channelPermissions:${spaceId}:${channelId}`;
}

export function scopedVoiceParticipantsKey(spaceId: string, channelId: string): string {
  return `voiceParticipants:${spaceId}:${channelId}`;
}

export function scopedChannelMessagesKey(spaceId: string, channelId: string): string {
  return `messages:${spaceId}:${channelId}`;
}
