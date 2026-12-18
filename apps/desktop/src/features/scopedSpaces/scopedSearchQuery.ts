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

/** One loaded result page: the cursor that fetched it and its row count. */
export interface ScopedSearchPage {
  cursor: string | null;
  count: number;
}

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
  /** The pages currently contributing to the bounded window, newest first. */
  pages: readonly ScopedSearchPage[];
  /** Cursors for pages before the window's first page, top of stack is nearest. */
  before: readonly (string | null)[];
}

export interface ScopedSearchState {
  entries: Record<string, ScopedSearchEntry>;
  /** LRU order: the oldest replaced key first. */
  recency: readonly string[];
  replace(key: string, entry: ScopedSearchEntry): void;
  remove(key: string): void;
  /** Keeps an open panel's (or in-flight request's) entry through eviction until released. */
  retain(key: string): () => void;
}

export type ScopedSearchStore = StoreApi<ScopedSearchState>;

function approximateEntryBytes(entry: ScopedSearchEntry): number {
  // JSON length approximates the retained strings and objects without retaining the text itself.
  return 64 + entry.query.length * 2 + JSON.stringify(entry.results).length + (entry.nextCursor?.length ?? 0) * 2;
}

function boundedEntry(entry: ScopedSearchEntry): ScopedSearchEntry {
  if (entry.results.length <= MAX_SCOPED_SEARCH_RESULTS) return entry;
  return { ...entry, results: entry.results.slice(0, MAX_SCOPED_SEARCH_RESULTS) };
}

export function createScopedSearchStore(): ScopedSearchStore {
  const leases = new Map<string, number>();
  return createStore<ScopedSearchState>()((set) => {
    function trim(entries: Record<string, ScopedSearchEntry>, recency: readonly string[], keep?: string): {
      entries: Record<string, ScopedSearchEntry>;
      recency: string[];
    } {
      let nextEntries = entries;
      let nextRecency = [...recency];
      const over = () => nextRecency.length > MAX_SCOPED_SEARCH_ENTRIES
        || (nextRecency.length > 1
          && nextRecency.reduce((sum, item) => sum + approximateEntryBytes(nextEntries[item]!), 0) > MAX_SCOPED_SEARCH_BYTES);
      while (over()) {
        const idle = nextRecency.find((item) => item !== keep && (leases.get(item) ?? 0) === 0);
        if (idle === undefined) break;
        const copy = { ...nextEntries };
        delete copy[idle];
        nextEntries = copy;
        nextRecency = nextRecency.filter((item) => item !== idle);
      }
      return { entries: nextEntries, recency: nextRecency };
    }
    return {
      entries: {},
      recency: [],
      replace: (key, entry) =>
        set((state) => {
          const entries: Record<string, ScopedSearchEntry> = { ...state.entries, [key]: boundedEntry(entry) };
          const recency = [...state.recency.filter((item) => item !== key && item in entries), key];
          return trim(entries, recency, key);
        }),
      remove: (key) =>
        set((state) => {
          if (!(key in state.entries)) return state;
          const entries: Record<string, ScopedSearchEntry> = { ...state.entries };
          delete entries[key];
          return { entries, recency: state.recency.filter((item) => item !== key) };
        }),
      retain: (key) => {
        leases.set(key, (leases.get(key) ?? 0) + 1);
        let released = false;
        return () => {
          if (released) return;
          released = true;
          const left = (leases.get(key) ?? 0) - 1;
          if (left > 0) leases.set(key, left);
          else leases.delete(key);
          set((state) => trim(state.entries, state.recency));
        };
      },
    };
  });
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
  const release = store.getState().retain(key);
  try {
    store.getState().replace(key, {
      status: "loading",
      query: validation.query,
      results: [],
      nextCursor: null,
      errorCode: null,
      requestGeneration: generation,
      pages: [],
      before: [],
    });
    try {
      const response = await scopedSearchMessages(spaceId, channelId, validation.query, null, limit);
      if (!isLatestSearchGeneration(store, key, generation)) return { ok: true };
      const results = response.results.slice(0, MAX_SCOPED_SEARCH_RESULTS);
      store.getState().replace(key, {
        status: "ready",
        query: validation.query,
        results,
        nextCursor: response.results.length > results.length ? null : response.nextCursor,
        errorCode: null,
        requestGeneration: generation,
        pages: [{ cursor: null, count: results.length }],
        before: [],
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
        pages: [],
        before: [],
      });
    }
    return { ok: true };
  } finally {
    release();
  }
}

/**
 * Appends the next page onto the end of an already-loaded result list while keeping the newest
 * {@link MAX_SCOPED_SEARCH_RESULTS} rows. When a page would push the window past that bound the
 * oldest (newest-first: first) page moves out and its cursor is kept in `before` so the reader
 * can page back to it; nothing is silently discarded. A no-op when nothing is cached yet for
 * this channel, the last page is already loaded (`nextCursor === null`), or a load is in flight.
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
    current.status === "loadingMore" ||
    current.status === "loadingPrevious"
  ) {
    return;
  }
  const cursor = current.nextCursor;
  const generation = nextRequestGeneration();
  const release = store.getState().retain(key);
  try {
    store.getState().replace(key, {
      ...current,
      status: "loadingMore",
      requestGeneration: generation,
      errorCode: null,
    });
    try {
      const response = await scopedSearchMessages(spaceId, channelId, current.query, cursor, limit);
      if (!isLatestSearchGeneration(store, key, generation)) return;
      let results = [...current.results, ...response.results];
      let pages = [...current.pages, { cursor, count: response.results.length }];
      const before = [...current.before];
      let nextCursor = response.nextCursor;
      while (results.length > MAX_SCOPED_SEARCH_RESULTS && pages.length > 1) {
        const dropped = pages[0]!;
        pages = pages.slice(1);
        results = results.slice(dropped.count);
        before.push(dropped.cursor);
      }
      if (results.length > MAX_SCOPED_SEARCH_RESULTS) results = results.slice(0, MAX_SCOPED_SEARCH_RESULTS);
      store.getState().replace(key, {
        status: "ready",
        query: current.query,
        results,
        nextCursor,
        errorCode: null,
        requestGeneration: generation,
        pages,
        before,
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
  } finally {
    release();
  }
}

/**
 * Pages the bounded window back toward newer matches by fetching the page recorded in `before`
 * and dropping the oldest page so the window stays within budget. The next "More results" click
 * follows the dropped page's cursor again.
 */
export async function loadPreviousScopedSearchResults(
  store: ScopedSearchStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_SEARCH_PAGE_LIMIT,
): Promise<void> {
  const key = scopedSearchKey(spaceId, channelId);
  const current = store.getState().entries[key];
  if (
    current === undefined ||
    current.before.length === 0 ||
    current.status === "loading" ||
    current.status === "loadingMore" ||
    current.status === "loadingPrevious"
  ) {
    return;
  }
  const cursor = current.before[current.before.length - 1]!;
  const pageLimit = Math.min(limit, MAX_SCOPED_SEARCH_RESULTS);
  const generation = nextRequestGeneration();
  const release = store.getState().retain(key);
  try {
    store.getState().replace(key, {
      ...current,
      status: "loadingPrevious",
      requestGeneration: generation,
      errorCode: null,
    });
    try {
      const response = await scopedSearchMessages(spaceId, channelId, current.query, cursor, pageLimit);
      if (!isLatestSearchGeneration(store, key, generation)) return;
      const before = current.before.slice(0, -1);
      // The stored pages stay continuous only while the refetched boundary still lands at
      // the same cursor. An insertion or deletion moves that cursor, so rebuild the window
      // from the requested cursor through the returned continuation instead of splicing.
      if (current.pages[0]?.cursor !== response.nextCursor) {
        let results = [...response.results];
        const pages: ScopedSearchPage[] = [{ cursor, count: response.results.length }];
        let nextCursor = response.nextCursor;
        while (results.length < MAX_SCOPED_SEARCH_RESULTS && nextCursor !== null) {
          const pageCursor = nextCursor;
          const remaining = Math.min(pageLimit, MAX_SCOPED_SEARCH_RESULTS - results.length);
          const next = await scopedSearchMessages(
            spaceId,
            channelId,
            current.query,
            pageCursor,
            remaining,
          );
          if (!isLatestSearchGeneration(store, key, generation)) return;
          pages.push({ cursor: pageCursor, count: next.results.length });
          results.push(...next.results);
          nextCursor = next.nextCursor;
        }
        if (results.length > MAX_SCOPED_SEARCH_RESULTS) {
          results = results.slice(0, MAX_SCOPED_SEARCH_RESULTS);
        }
        store.getState().replace(key, {
          status: "ready",
          query: current.query,
          results,
          nextCursor,
          errorCode: null,
          requestGeneration: generation,
          pages,
          before,
        });
        return;
      }
      let results = [...response.results, ...current.results];
      let pages = [{ cursor, count: response.results.length }, ...current.pages];
      let nextCursor = current.nextCursor;
      while (results.length > MAX_SCOPED_SEARCH_RESULTS && pages.length > 1) {
        const dropped = pages[pages.length - 1]!;
        pages = pages.slice(0, -1);
        results = results.slice(0, results.length - dropped.count);
        nextCursor = dropped.cursor;
      }
      if (results.length > MAX_SCOPED_SEARCH_RESULTS) results = results.slice(0, MAX_SCOPED_SEARCH_RESULTS);
      store.getState().replace(key, {
        status: "ready",
        query: current.query,
        results,
        nextCursor,
        errorCode: null,
        requestGeneration: generation,
        pages,
        before,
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
  } finally {
    release();
  }
}

/** Drops this channel's cached search entry -- called when the panel closes or the selected channel changes, so a stale query/result list is never shown for a newly (re)opened panel and nothing about an abandoned search lingers past the session that started it. */
export function clearScopedSearch(store: ScopedSearchStore, spaceId: string, channelId: string): void {
  store.getState().remove(scopedSearchKey(spaceId, channelId));
}
