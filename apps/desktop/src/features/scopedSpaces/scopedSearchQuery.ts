// Per-channel message search query cache (ADR 0055 plan slice S7b2d): a
// small dedicated store for `ScopedChannelSearchPanel`'s own query/results/
// paging state. Kept separate from `scopedSpaceQueryStore.ts` (S7b2a)
// rather than added as a sixth entry kind there: a search session is
// transient, single-panel UI state scoped to whichever channel the panel is
// currently open for, not canonical cross-component projection data the
// rest of the shell subscribes to (the frontend rule "component-local transient
// state" bucket, not "backend canonical projection").
//
// Follows the exact same request-generation discipline
// `scopedChannelMessagesQuery.ts` uses for the message timeline: a fetch
// captures a generation before it awaits, writes an in-flight marker, and
// only ever writes its result if the entry's generation has not moved on in
// the meantime -- so a late page for a since-replaced query (a new search,
// or a since-closed/reopened panel) can never land (brief: "generation
// guards so a late page for an old query never lands in a new query's
// results"). `nextRequestGeneration` is `scopedSpaceQueryRuntime.ts`'s own
// process-wide counter -- reused rather than duplicated, matching that
// function's own doc ("one counter serves every resource kind") -- but
// `isLatestGeneration` is not, since it is typed against that other
// store's own `ScopedSpaceQueryStore`; this file's own three-line
// equivalent below is cheaper than threading an unrelated store type
// through a shared helper only this file and that one would ever call.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedSearchMessages } from "../../bridge/scopedCategoriesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import { nextRequestGeneration } from "./scopedSpaceQueryRuntime";
import { validateScopedSearchQuery, type ScopedSearchStatus } from "./scopedSearchModel";

const DEFAULT_SCOPED_SEARCH_PAGE_LIMIT = 50;
/** The search cache keeps at most this many channel/query entries and approximate bytes. */
export const MAX_SCOPED_SEARCH_ENTRIES = 8;
export const MAX_SCOPED_SEARCH_BYTES = 4 * 1024 * 1024;
/** One query keeps at most this many newest results in memory; its cursor continues paging. */
export const MAX_SCOPED_SEARCH_RESULTS = 200;

export interface ScopedSearchEntry {
  status: ScopedSearchStatus;
  /** The last *validated* (trimmed) query text this entry's results answer -- never the raw, possibly-invalid field input. */
  query: string;
  /** Newest-first, joined across pages, exactly as `scopedSearchMessages` returned them -- never reordered or re-filtered (brief: "Matching folds case and accents on the backend ... do not re-filter"). */
  results: ScopedMessage[];
  /** The cursor for the next page; `null` means the last page is already loaded. A page may come back with zero `results` and a non-null cursor -- still keep offering "more" (brief). */
  nextCursor: string | null;
  errorCode: string | null;
  requestGeneration: number;
}

export interface ScopedSearchState {
  entries: Record<string, ScopedSearchEntry>;
  /** LRU order: the oldest replaced key first. */
  recency: readonly string[];
  replace(key: string, entry: ScopedSearchEntry): void;
  remove(key: string): void;
}

export type ScopedSearchStore = StoreApi<ScopedSearchState>;

function approximateEntryBytes(entry: ScopedSearchEntry): number {
  // JSON length approximates the retained strings and objects without retaining the text itself.
  return 64 + entry.query.length * 2 + JSON.stringify(entry.results).length + (entry.nextCursor?.length ?? 0) * 2;
}

function boundedEntry(entry: ScopedSearchEntry): ScopedSearchEntry {
  return entry.results.length <= MAX_SCOPED_SEARCH_RESULTS
    ? entry
    : { ...entry, results: entry.results.slice(0, MAX_SCOPED_SEARCH_RESULTS) };
}

export function createScopedSearchStore(): ScopedSearchStore {
  return createStore<ScopedSearchState>()((set) => ({
    entries: {},
    recency: [],
    replace: (key, entry) =>
      set((state) => {
        const entries: Record<string, ScopedSearchEntry> = { ...state.entries, [key]: boundedEntry(entry) };
        let recency = [...state.recency.filter((item) => item !== key && item in entries), key];
        const totalBytes = () => recency.reduce((sum, item) => sum + approximateEntryBytes(entries[item]!), 0);
        while (
          recency.length > MAX_SCOPED_SEARCH_ENTRIES
          || (recency.length > 1 && totalBytes() > MAX_SCOPED_SEARCH_BYTES)
        ) {
          const oldest = recency.find((item) => item !== key) ?? recency[0];
          if (oldest === undefined) break;
          delete entries[oldest];
          recency = recency.filter((item) => item !== oldest);
        }
        return { entries, recency };
      }),
    remove: (key) =>
      set((state) => {
        if (!(key in state.entries)) return state;
        const entries: Record<string, ScopedSearchEntry> = { ...state.entries };
        delete entries[key];
        return { entries, recency: state.recency.filter((item) => item !== key) };
      }),
  }));
}

export const scopedSearchStore = createScopedSearchStore();

export function scopedSearchKey(spaceId: string, channelId: string): string {
  return `search:${spaceId}:${channelId}`;
}

export function useScopedSearchQuery(spaceId: string, channelId: string): ScopedSearchEntry | null {
  const key = scopedSearchKey(spaceId, channelId);
  return useStore(scopedSearchStore, (state) => state.entries[key] ?? null);
}

function isLatestSearchGeneration(store: ScopedSearchStore, key: string, generation: number): boolean {
  return store.getState().entries[key]?.requestGeneration === generation;
}

export type ScopedSearchSubmitResult =
  | { ok: true }
  | { ok: false; reason: "empty" | "too_long" | "control_characters" };

/**
 * Validates `rawQuery`; only a valid query ever replaces this channel's
 * search entry and reaches the bridge (brief: "validate ... before
 * invoking" -- an invalid query never calls `scopedSearchMessages` and
 * never disturbs whatever entry/results are already cached, so the caller
 * can show its own inline validation message beside the still-visible
 * previous results). A valid submission always starts a fresh page at a
 * new generation, even if it repeats the entry's own current `query`
 * (brief: "Changing the query resets paging").
 */
export async function searchScopedChannelMessages(
  store: ScopedSearchStore,
  spaceId: string,
  channelId: string,
  rawQuery: string,
  limit: number = DEFAULT_SCOPED_SEARCH_PAGE_LIMIT,
): Promise<ScopedSearchSubmitResult> {
  const validation = validateScopedSearchQuery(rawQuery);
  if (!validation.ok) return { ok: false, reason: validation.reason };
  const key = scopedSearchKey(spaceId, channelId);
  const generation = nextRequestGeneration();
  store.getState().replace(key, {
    status: "loading",
    query: validation.query,
    results: [],
    nextCursor: null,
    errorCode: null,
    requestGeneration: generation,
  });
  try {
    const response = await scopedSearchMessages(spaceId, channelId, validation.query, null, limit);
    if (!isLatestSearchGeneration(store, key, generation)) return { ok: true };
    store.getState().replace(key, {
      status: "ready",
      query: validation.query,
      results: response.results,
      nextCursor: response.nextCursor,
      errorCode: null,
      requestGeneration: generation,
    });
  } catch (error) {
    if (!isLatestSearchGeneration(store, key, generation)) return { ok: true };
    store.getState().replace(key, {
      status: "error",
      query: validation.query,
      results: [],
      nextCursor: null,
      errorCode: commandErrorCode(error),
      requestGeneration: generation,
    });
  }
  return { ok: true };
}

/**
 * Appends the next page onto the end of an already-loaded result list,
 * following `nextCursor` unchanged -- including resuming from a page that
 * itself came back with zero results but a non-null cursor (brief: "keep
 * offering 'more' until nextCursor is null"). A no-op when nothing is
 * cached yet for this channel, the last page is already loaded
 * (`nextCursor === null`), or a load is already in flight.
 */
export async function loadMoreScopedSearchResults(
  store: ScopedSearchStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_SEARCH_PAGE_LIMIT,
): Promise<void> {
  const key = scopedSearchKey(spaceId, channelId);
  const current = store.getState().entries[key];
  if (
    current === undefined ||
    current.nextCursor === null ||
    current.status === "loading" ||
    current.status === "loadingMore"
  ) {
    return;
  }
  const cursor = current.nextCursor;
  const generation = nextRequestGeneration();
  store.getState().replace(key, {
    ...current,
    status: "loadingMore",
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedSearchMessages(spaceId, channelId, current.query, cursor, limit);
    if (!isLatestSearchGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      status: "ready",
      query: current.query,
      results: [...current.results, ...response.results].slice(0, MAX_SCOPED_SEARCH_RESULTS),
      nextCursor: response.nextCursor,
      errorCode: null,
      requestGeneration: generation,
    });
  } catch (error) {
    if (!isLatestSearchGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      ...current,
      status: "error",
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/** Drops this channel's cached search entry -- called when the panel closes or the selected channel changes, so a stale query/result list is never shown for a newly (re)opened panel and nothing about an abandoned search lingers past the session that started it. */
export function clearScopedSearch(store: ScopedSearchStore, spaceId: string, channelId: string): void {
  store.getState().remove(scopedSearchKey(spaceId, channelId));
}
