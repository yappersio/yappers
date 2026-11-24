// Canonical scoped-protocol query cache (ADR 0055 plan slice S7b2a): the
// Space list, each Space's channels/categories and members, per-channel
// message pages, each Space's pending join requests, (ADR 0055 plan slice
// S36a) the local account's moderation standing in each Space, (ADR 0055
// plan slice S36b) each Space's roles, (ADR 0055 plan slice S36c) each
// channel's access list, (7f) the local account's permissions in each channel
// with the channel's overrides, and (plan slice V9) each voice channel's
// participants. Routes and the shell read this account-scoped cache; query
// actions and invalidation refresh it through the typed bridge in `src/bridge`.
//
// One flat `entries` map is keyed by query kind and target, with an `order`
// list for a bound on total entries across the ten entry kinds below.
// The Space list is pinned, and visible readers lease their keys so
// idle prefetch cannot evict the data they are showing. Hidden Activity
// readers release their leases when React pauses their effects.
// Background reads stay refreshing internally; their visible indicator waits one second.

import { useLayoutEffect, useRef } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedChannelPermissions } from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedJoinRequestSummary } from "../../bridge/scopedJoinBridge";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type {
  ScopedOwnershipOffer,
  ScopedRoleSummary,
} from "../../bridge/scopedRolesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { dropSpacePhotoMarks } from "../../state/photos/personPhotos";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceMember,
  ScopedSpaceSummary,
  ScopedSyncingSpace,
} from "../../bridge/scopedSpacesBridge";
import { shareStructure } from "../../state/structuralShare";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedRefreshPolicy } from "./scopedRefreshPolicy";

export type ScopedQueryStatus =
  | "idle"
  | "loading"
  | "refreshing"
  | "loadingMore"
  | "ready"
  | "catchingUp"
  | "error";

interface ScopedEntryBase {
  status: ScopedQueryStatus;
  /** Presentation only: false during the first second of a background read. */
  refreshVisible?: boolean;
  /** Set by the dispatching fetch action before it awaits anything; a resolving fetch only ever writes its result when this still matches, so a late response can never overwrite a newer fetch's data (see `scopedSpaceQueryRuntime.ts`'s own `isLatestGeneration`). */
  requestGeneration: number;
  errorCode: string | null;
}

export interface ScopedSpaceListEntry extends ScopedEntryBase {
  kind: "spaceList";
  spaces: ScopedSpaceSummary[];
  /** Spaces the account's directory lists that this device holds nothing of yet (ADR 0055 decision 63). */
  syncing: ScopedSyncingSpace[];
  /** Live Spaces past the 1,024-entry directory bound that the list cannot show. */
  directoryOverflow?: number;
}

export interface ScopedSpaceChannelsEntry extends ScopedEntryBase {
  kind: "channels";
  spaceId: string;
  channels: ScopedChannelSummary[];
  categories: ScopedCategorySummary[];
}

export interface ScopedSpacesDashboardEntry extends ScopedEntryBase {
  kind: "spacesDashboard";
  spaces: ScopedSpaceDashboard[];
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
  /** US-08: requests this device refused because the list was full, and when it last did. */
  refusedCount: number;
  lastRefusedAtMs: number | null;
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
  /** The Space's open ownership offers (ADR 0063). */
  offers: ScopedOwnershipOffer[];
}

export interface ScopedChannelAccessEntry extends ScopedEntryBase {
  kind: "channelAccess";
  spaceId: string;
  channelId: string;
  /** The channel's live grants, in the backend's ascending grant id order. */
  grants: ScopedChannelAccessGrant[];
}

export interface ScopedChannelPermissionsEntry extends ScopedEntryBase {
  kind: "channelPermissions";
  spaceId: string;
  channelId: string;
  /** `null` until a fetch for this channel first succeeds; a failed refresh keeps the prior standing, like every other entry's retained data. */
  permissions: ScopedChannelPermissions | null;
}

export interface ScopedVoiceParticipantsEntry extends ScopedEntryBase {
  kind: "voiceParticipants";
  spaceId: string;
  channelId: string;
  /** Every participant device in the backend's order, each with this device's voice link to it. */
  participants: ScopedVoiceParticipant[];
}

/**
 * One channel's bounded message window (`scopedMessageWindow.ts`, audit FE-01/FE-04). The
 * per-row fields are optional so an entry written with `messages` alone still reads: such
 * rows count as never read, and only the oldest carries `nextCursor` below it.
 */
export interface ScopedChannelMessagesEntry extends ScopedEntryBase {
  kind: "messages";
  spaceId: string;
  channelId: string;
  /** Newest-first, in G9 order; at most `SCOPED_WINDOW_MAX_ROWS` rows once trimmed. */
  messages: ScopedMessage[];
  /** The cursor for the next *older* page; `null` means the oldest message is already loaded. */
  nextCursor: string | null;
  /** Per row: the generation of the read that last returned it. */
  readAt?: readonly number[];
  /** Per row: a cursor for the rows strictly older than it, where a read ended at it. */
  below?: readonly (string | null)[];
  /** The window stops short of the newest message (the reader paged far up, or jumped). */
  hasNewer?: boolean;
  /** The generation of the channel's last change notice: rows read before it may be stale. */
  changedAt?: number;
  /** Which way a `loadingMore` load pages. */
  paging?: "older" | "newer";
  /** #F2: a change arrived while no reader held the channel; the next showing reads it. */
  stale?: boolean;
}

export type ScopedQueryEntry =
  | ScopedSpaceListEntry
  | ScopedSpacesDashboardEntry
  | ScopedSpaceChannelsEntry
  | ScopedSpaceMembersEntry
  | ScopedJoinRequestsEntry
  | ScopedSpaceModerationEntry
  | ScopedSpaceRolesEntry
  | ScopedChannelAccessEntry
  | ScopedChannelPermissionsEntry
  | ScopedVoiceParticipantsEntry
  | ScopedChannelMessagesEntry;

export interface ScopedSpaceQueryState {
  accountId: string | null;
  entries: Record<string, ScopedQueryEntry>;
  order: string[];
  /** Resets every cached entry when the active account changes; data is never shown across accounts. */
  activateAccount(accountId: string): void;
  replace(key: string, entry: ScopedQueryEntry): void;
  remove(key: string): void;
  /** Protects a visible reader's key until cleanup; several readers may share it. */
  retain(accountId: string, key: string): () => void;
  /** Whether a visible reader holds `key` now. */
  isLeased(key: string): boolean;
  /** Workspace-owned cached keys do not refresh while no visible view retains them. */
  retainWorkspace(accountId: string, key: string): () => void;
  shouldRefresh(key: string): boolean;
  reset(): void;
}

export type ScopedSpaceQueryStore = StoreApi<ScopedSpaceQueryState>;

/**
 * The cache target. The pinned list and visible leases can exceed it until readers leave.
 * It counts entries; each channel's message window bounds its own rows and bytes.
 */
export const MAX_SCOPED_QUERY_ENTRIES = 64;

export function createScopedSpaceQueryStore(): ScopedSpaceQueryStore {
  const leases = new Map<string, Map<string, number>>();
  const workspaceKeys = new Set<string>();
  return createStore<ScopedSpaceQueryState>()((set, get) => {
    const refresh = createScopedRefreshPolicy(
      (key) => get().entries[key],
      (key, entry) => set((state) => ({ entries: { ...state.entries, [key]: entry } })),
    );
    return {
      accountId: null,
      entries: {},
      order: [],
      activateAccount: (accountId) =>
        set((state) => {
          if (state.accountId === accountId) return state;
          refresh.clear();
          leases.clear();
          workspaceKeys.clear();
          return { accountId, entries: {}, order: [] };
        }),
      replace: (key, entry) =>
        set((state) => {
          const shown = state.entries[key];
          // A read that brings back what is already held keeps its identity (`sameShownEntry`);
          // the refresh policy then marks the shared entry, and its timer holds that exact marker.
          const prepared = refresh.prepare(key, shareStructure(shown, entry));
          if (shown !== undefined && quietOverReady(shown, prepared)) {
            // A background read's marker over data already shown: every fetch action reads it
            // (its generation, its window marks) from `getState()`, but nothing on screen would
            // change, so no subscriber is told. Its result, or its one-second reveal, is.
            state.entries[key] = prepared;
            return state;
          }
          const order = [...state.order.filter((candidate) => candidate !== key), key];
          const entries = { ...state.entries, [key]: prepared };
          if (order.length <= MAX_SCOPED_QUERY_ENTRIES) {
            return { entries, order };
          }
          const visible = state.accountId === null ? undefined : leases.get(state.accountId);
          let excess = order.length - MAX_SCOPED_QUERY_ENTRIES;
          const boundedOrder = order.filter((candidate) => {
            if (excess === 0 || candidate === SCOPED_SPACE_LIST_KEY || visible?.has(candidate)) return true;
            refresh.cancel(candidate);
            const removed = entries[candidate];
            if (removed?.kind === "members") dropSpacePhotoMarks(removed.spaceId);
            delete entries[candidate];
            excess -= 1;
            return false;
          });
          return { entries, order: boundedOrder };
        }),
      retain: (accountId, key) => {
        let accountLeases = leases.get(accountId);
        if (accountLeases === undefined) {
          accountLeases = new Map();
          leases.set(accountId, accountLeases);
        }
        accountLeases.set(key, (accountLeases.get(key) ?? 0) + 1);
        let released = false;
        return () => {
          if (released) return;
          released = true;
          const count = accountLeases.get(key) ?? 0;
          if (count > 1) accountLeases.set(key, count - 1);
          else accountLeases.delete(key);
          if (accountLeases.size === 0 && leases.get(accountId) === accountLeases) leases.delete(accountId);
        };
      },
      retainWorkspace: (accountId, key) => {
        if (get().accountId !== accountId) return () => {};
        workspaceKeys.add(key);
        return get().retain(accountId, key);
      },
      shouldRefresh: (key) => !workspaceKeys.has(key) || (leases.get(get().accountId ?? "")?.get(key) ?? 0) > 0,
      isLeased: (key) => (leases.get(get().accountId ?? "")?.get(key) ?? 0) > 0,
      remove: (key) =>
        set((state) => {
          refresh.cancel(key);
          if (!(key in state.entries)) return state;
          const removed = state.entries[key];
          if (removed?.kind === "members") dropSpacePhotoMarks(removed.spaceId);
          const entries = { ...state.entries };
          delete entries[key];
          return { entries, order: state.order.filter((candidate) => candidate !== key) };
        }),
      reset: () => {
        refresh.clear();
        leases.clear();
        workspaceKeys.clear();
        set({ accountId: null, entries: {}, order: [] });
      },
    };
  });
}

/** What a background read's marker may change of an entry without anything on screen changing. */
const QUIET_FIELDS = new Set(["status", "refreshVisible", "requestGeneration", "errorCode", "changedAt", "readAt", "below"]);

/**
 * Whether `next` is a quiet background-read marker (`scopedRefreshPolicy.ts`) over a ready entry
 * that it leaves showing the same rows: only the read's bookkeeping differs.
 */
function quietOverReady(shown: ScopedQueryEntry, next: ScopedQueryEntry): boolean {
  if (shown.status !== "ready" || shown.errorCode !== null) return false;
  if (next.status !== "refreshing" || next.refreshVisible !== false) return false;
  const shownFields = shown as unknown as Record<string, unknown>;
  const nextFields = next as unknown as Record<string, unknown>;
  const keys = new Set([...Object.keys(shownFields), ...Object.keys(nextFields)]);
  for (const key of keys) {
    if (!QUIET_FIELDS.has(key) && !Object.is(shownFields[key], nextFields[key])) return false;
  }
  return true;
}

export const scopedSpaceQueryStore = createScopedSpaceQueryStore();

/** The status a reader draws: a quiet background read draws as the settled data it keeps. */
function shownStatus(entry: ScopedQueryEntry): ScopedQueryStatus {
  return entry.status === "refreshing" && entry.refreshVisible === false ? "ready" : entry.status;
}

const UNSHOWN_FIELDS = new Set(["status", "refreshVisible", "requestGeneration"]);

/**
 * Whether a reader draws `a` and `b` alike: the same data (by identity) and the same shown
 * status. A quiet background read's marker over shown data (`scopedRefreshPolicy.ts`) and its
 * request generation change nothing a reader draws; fetchers read the store, not the readers.
 */
export function sameShownEntry(a: ScopedQueryEntry | null, b: ScopedQueryEntry | null): boolean {
  if (a === b) return true;
  if (a === null || b === null || a.kind !== b.kind || shownStatus(a) !== shownStatus(b)) return false;
  const left = a as unknown as Record<string, unknown>;
  const right = b as unknown as Record<string, unknown>;
  const fields = Object.keys(left).filter((field) => !UNSHOWN_FIELDS.has(field));
  return fields.length === Object.keys(right).filter((field) => !UNSHOWN_FIELDS.has(field)).length &&
    fields.every((field) => field in right && Object.is(left[field], right[field]));
}

/** `useShallow` for query entries: the previous entries while a reader would draw them alike. */
function useShownEntries<Selected extends (ScopedQueryEntry | null)[]>(
  select: (state: ScopedSpaceQueryState) => Selected,
): (state: ScopedSpaceQueryState) => Selected {
  const previous = useRef<Selected | undefined>(undefined);
  return (state) => {
    const next = select(state);
    const kept = previous.current;
    if (kept !== undefined && kept.length === next.length &&
      next.every((entry, index) => sameShownEntry(kept[index], entry))) return kept;
    previous.current = next;
    return next;
  };
}

export function useScopedSpaceQuery(
  accountId: string,
  key: string,
): ScopedQueryEntry | null {
  useLayoutEffect(() => scopedSpaceQueryStore.getState().retain(accountId, key), [accountId, key]);
  const [entry] = useStore(scopedSpaceQueryStore, useShownEntries((state) =>
    [state.accountId === accountId ? (state.entries[key] ?? null) : null],
  ));
  return entry;
}

/**
 * Several entries at once, in the order of `keys`; the list only changes when a reader would
 * draw one of its entries differently (`sameShownEntry`).
 */
export function useScopedSpaceQueries(
  accountId: string,
  keys: readonly string[],
): (ScopedQueryEntry | null)[] {
  const signature = JSON.stringify(keys);
  useLayoutEffect(() => {
    const releases = (JSON.parse(signature) as string[]).map((key) =>
      scopedSpaceQueryStore.getState().retain(accountId, key),
    );
    return () => releases.forEach((release) => release());
  }, [accountId, signature]);
  return useStore(
    scopedSpaceQueryStore,
    useShownEntries((state) =>
      keys.map((key) => (state.accountId === accountId ? (state.entries[key] ?? null) : null)),
    ),
  );
}
