// Canonical scoped-protocol query cache (ADR 0055 plan slice S7b2a): the
// Space list, each Space's channels/categories and members, per-channel
// message pages, each Space's pending join requests, (ADR 0055 plan slice
// S36a) the local account's moderation standing in each Space, (ADR 0055
// plan slice S36b) each Space's roles, (ADR 0055 plan slice S36c) each
// channel's access list, and (plan slice V9) each voice channel's
// participants. Data layer only -- no component or
// route reads this store yet; `scopedSpaceQueries.ts`,
// `scopedChannelMessagesQuery.ts`, `scopedVoiceParticipantsQuery.ts` and
// `scopedSpaceInvalidation.ts` are the only writers, driving it through the
// typed bridge in `src/bridge`.
//
// Mirrors `features/spaces/spaceQueryStore.ts`'s own shape -- one flat
// `entries` map keyed by an opaque string, an `order` list for a simple
// bound on total entries -- generalised to the nine scoped entry kinds
// below instead of that file's nine legacy ones, and without that file's
// own lease/visibility eviction (no component owns a "this query is
// currently on screen" lease yet; a future UI slice can add one once it
// exists, the same way `SpaceQueryAdapter.ts` does today).

import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedJoinRequestSummary } from "../../bridge/scopedJoinBridge";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceMember,
  ScopedSpaceSummary,
  ScopedSyncingSpace,
} from "../../bridge/scopedSpacesBridge";

export type ScopedQueryStatus =
  | "idle"
  | "loading"
  | "refreshing"
  | "loadingMore"
  | "ready"
  | "error";

interface ScopedEntryBase {
  status: ScopedQueryStatus;
  /** Set by the dispatching fetch action before it awaits anything; a resolving fetch only ever writes its result when this still matches, so a late response can never overwrite a newer fetch's data (see `scopedSpaceQueryRuntime.ts`'s own `isLatestGeneration`). */
  requestGeneration: number;
  errorCode: string | null;
}

export interface ScopedSpaceListEntry extends ScopedEntryBase {
  kind: "spaceList";
  spaces: ScopedSpaceSummary[];
  /** Spaces the account's directory lists that this device holds nothing of yet (ADR 0055 decision 63). */
  syncing: ScopedSyncingSpace[];
}

export interface ScopedSpaceChannelsEntry extends ScopedEntryBase {
  kind: "channels";
  spaceId: string;
  channels: ScopedChannelSummary[];
  categories: ScopedCategorySummary[];
}

export interface ScopedSpaceMembersEntry extends ScopedEntryBase {
  kind: "members";
  spaceId: string;
  members: ScopedSpaceMember[];
}

export interface ScopedJoinRequestsEntry extends ScopedEntryBase {
  kind: "joinRequests";
  spaceId: string;
  requests: ScopedJoinRequestSummary[];
}

export interface ScopedSpaceModerationEntry extends ScopedEntryBase {
  kind: "moderation";
  spaceId: string;
  /** `null` until a fetch for this Space first succeeds; a failed refresh keeps the prior standing, like every other entry's retained data. */
  moderation: ScopedSpaceModeration | null;
}

export interface ScopedSpaceRolesEntry extends ScopedEntryBase {
  kind: "roles";
  spaceId: string;
  /** In the order the roles were defined. */
  roles: ScopedRoleSummary[];
}

export interface ScopedChannelAccessEntry extends ScopedEntryBase {
  kind: "channelAccess";
  spaceId: string;
  channelId: string;
  /** The channel's live grants, in the backend's ascending grant id order. */
  grants: ScopedChannelAccessGrant[];
}

export interface ScopedVoiceParticipantsEntry extends ScopedEntryBase {
  kind: "voiceParticipants";
  spaceId: string;
  channelId: string;
  /** Every participant device in the backend's order, each with this device's voice link to it. */
  participants: ScopedVoiceParticipant[];
}

export interface ScopedChannelMessagesEntry extends ScopedEntryBase {
  kind: "messages";
  spaceId: string;
  channelId: string;
  /** Newest-first, joined across pages; `loadOlderScopedChannelMessages` appends an older page onto the end. */
  messages: ScopedMessage[];
  /** The cursor for the next *older* page; `null` means the oldest message is already loaded. */
  nextCursor: string | null;
}

export type ScopedQueryEntry =
  | ScopedSpaceListEntry
  | ScopedSpaceChannelsEntry
  | ScopedSpaceMembersEntry
  | ScopedJoinRequestsEntry
  | ScopedSpaceModerationEntry
  | ScopedSpaceRolesEntry
  | ScopedChannelAccessEntry
  | ScopedVoiceParticipantsEntry
  | ScopedChannelMessagesEntry;

export interface ScopedSpaceQueryState {
  accountId: string | null;
  entries: Record<string, ScopedQueryEntry>;
  order: string[];
  /** Resets every cached entry when the active account changes, matching `spaceQueryStore.ts`'s own `activateAccount`: this cache is account-scoped canonical data, never shown across an account switch. */
  activateAccount(accountId: string): void;
  replace(key: string, entry: ScopedQueryEntry): void;
  remove(key: string): void;
  reset(): void;
}

export type ScopedSpaceQueryStore = StoreApi<ScopedSpaceQueryState>;

/** A generous bound on distinct cached entries (Spaces, channel lists, channel message pages, member lists, join-request lists, moderation standings, role lists, channel access lists, voice participant lists combined) -- matches `spaceQueryStore.ts`'s own `MAX_SPACE_QUERY_ENTRIES`. Exceeding it evicts the least-recently-replaced entry first; nothing currently prevents an evicted entry's next read from simply fetching again. */
export const MAX_SCOPED_QUERY_ENTRIES = 64;

export function createScopedSpaceQueryStore(): ScopedSpaceQueryStore {
  return createStore<ScopedSpaceQueryState>()((set) => ({
    accountId: null,
    entries: {},
    order: [],
    activateAccount: (accountId) =>
      set((state) =>
        state.accountId === accountId ? state : { accountId, entries: {}, order: [] },
      ),
    replace: (key, entry) =>
      set((state) => {
        const order = [...state.order.filter((candidate) => candidate !== key), key];
        const entries = { ...state.entries, [key]: entry };
        if (order.length <= MAX_SCOPED_QUERY_ENTRIES) {
          return { entries, order };
        }
        const evicted = order.slice(0, order.length - MAX_SCOPED_QUERY_ENTRIES);
        const boundedOrder = order.slice(order.length - MAX_SCOPED_QUERY_ENTRIES);
        const boundedEntries = { ...entries };
        for (const evictedKey of evicted) delete boundedEntries[evictedKey];
        return { entries: boundedEntries, order: boundedOrder };
      }),
    remove: (key) =>
      set((state) => {
        if (!(key in state.entries)) return state;
        const entries = { ...state.entries };
        delete entries[key];
        return { entries, order: state.order.filter((candidate) => candidate !== key) };
      }),
    reset: () => set({ accountId: null, entries: {}, order: [] }),
  }));
}

export const scopedSpaceQueryStore = createScopedSpaceQueryStore();

export function useScopedSpaceQuery(
  accountId: string,
  key: string,
): ScopedQueryEntry | null {
  return useStore(scopedSpaceQueryStore, (state) =>
    state.accountId === accountId ? (state.entries[key] ?? null) : null,
  );
}

/** Several entries at once, in the order of `keys`; the list only changes when one of its entries does. */
export function useScopedSpaceQueries(
  accountId: string,
  keys: readonly string[],
): (ScopedQueryEntry | null)[] {
  return useStore(
    scopedSpaceQueryStore,
    useShallow((state) =>
      keys.map((key) => (state.accountId === accountId ? (state.entries[key] ?? null) : null)),
    ),
  );
}
