// What the shared-content panel has read (test round 1, T23), pure of React: one list per tab, each
// read a page at a time on its own cursor, newest first, and a search that filters what is read.
//
// A page can hold no row at all while its cursor is still set (a long stretch of messages without
// any file), and a search can hide every row of the pages read. So the panel keeps asking while a
// cursor comes back, and `dry` counts the pages that added nothing the search shows: past
// `STALL_PAGES` the list stops asking by itself and offers "Keep looking", so a long history never
// makes the backend read on for a reader who is not there.
//
// Loads are serialised per tab (a second ask while one runs does nothing) and never repeat by
// themselves after a failure. A read that ends in an error keeps the rows and the cursor it had.

import { createStore, type StoreApi } from "zustand/vanilla";

import { commandErrorCode } from "../../../bridge/backend";
import {
  SHARED_CONTENT_KINDS,
  sharedRowShown,
  type SharedContentKind,
  type SharedRow,
} from "./sharedContentModel";

/** Pages in a row that add nothing the search shows, before the list stops asking by itself. */
export const STALL_PAGES = 4;

export const SHARED_PAGE_SIZE = 30;
/** Only these pages retain rows; preceding page cursors remain reloadable. */
export const SHARED_RETAINED_PAGES = 5;

export interface SharedPage<Row> {
  rows: readonly Row[];
  /** Where the next older page starts; null once the oldest message was read. */
  next: string | null;
}

export type SharedKindStatus = "idle" | "loading" | "more" | "ready" | "error";

export interface SharedKindState<Row> {
  /** Newest first, each once. */
  rows: readonly Row[];
  startPage: number;
  readingPrevious: boolean;
  /** The next older page's start, null once the oldest message was read (also before any page). */
  cursor: string | null;
  status: SharedKindStatus;
  errorCode: string | null;
  /** The failed read was the tab's first: there is no cursor to resume from. */
  failedFirst: boolean;
  /** Pages read since one last added a row the search shows. */
  dry: number;
}

export interface SharedContentState<Row> {
  active: SharedContentKind;
  query: string;
  kinds: Readonly<Record<SharedContentKind, SharedKindState<Row>>>;
}

export interface SharedContentOptions<Row> {
  load(kind: SharedContentKind, cursor: string | null, limit: number): Promise<SharedPage<Row>>;
  /**
   * Rows the panel never shows (a Space channel's blocked authors'). Read anew at each page and
   * each draw, so a block or an unblock while the panel is open applies at once; a page whose rows
   * are all hidden counts as one that added nothing, so a long stretch of a blocked author's files
   * never makes the list read on for a reader who is not there.
   */
  hidden?(row: Row): boolean;
  pageSize?: number;
  stallPages?: number;
}

export interface SharedContent<Row> {
  store: StoreApi<SharedContentState<Row>>;
  /** Shows a tab, reading its first page on the first visit. */
  select(kind: SharedContentKind): void;
  setQuery(query: string): void;
  /**
   * Reads the next older page of a tab: nothing while a read runs, after a failure (that is
   * `retry`), once the oldest is read, or while the tab is stalled unless `force`.
   */
  loadMore(kind: SharedContentKind, options?: { force?: boolean }): void;
  /** Reloads the page immediately before the retained window. */
  loadPrevious(kind: SharedContentKind): void;
  /** Reads a failed page again. */
  retry(kind: SharedContentKind): void;
  /** Reconciles each loaded tab, including edits and removals, within its bounded retained window. */
  refreshNewest(): void;
}

const idleKind = <Row>(): SharedKindState<Row> => ({
  rows: [],
  startPage: 0,
  readingPrevious: false,
  cursor: null,
  status: "idle",
  errorCode: null,
  failedFirst: false,
  dry: 0,
});

/** Whether a tab has more to read but has stopped asking by itself. */
export function sharedKindStalled(state: SharedKindState<unknown>, stallPages = STALL_PAGES): boolean {
  return state.status === "ready" && state.cursor !== null && state.dry >= stallPages;
}

/** What a tab's body shows (pure): the first page on its way or failed, no rows to show, or the rows. */
export type SharedListView =
  | { kind: "loading" }
  | { kind: "failed" }
  /** Nothing is shared; `more`: older messages have not been read and may hold some. */
  | { kind: "empty"; more: boolean }
  /** The search hides every row read; `more`: older ones have not been read. */
  | { kind: "no-match"; more: boolean }
  | { kind: "rows" };

/**
 * `visible` is how many of the tab's rows the search shows, and `unhidden` how many the panel does
 * not hide: a blocked author's files leave a tab as empty as if they were never shared, not as one
 * a search found nothing in.
 */
export function sharedListView(
  state: SharedKindState<unknown>,
  visible: number,
  unhidden: number = state.rows.length,
): SharedListView {
  if (state.status === "idle" || (state.status === "loading" && state.rows.length === 0)) {
    return { kind: "loading" };
  }
  if (state.status === "error" && state.failedFirst) return { kind: "failed" };
  if (visible > 0) return { kind: "rows" };
  const more = state.cursor !== null;
  return unhidden === 0 ? { kind: "empty", more } : { kind: "no-match", more };
}

/** What sits under a tab's rows (pure): a read running, a failed one, the way on, or the end. */
export type SharedListFooter = "none" | "looking" | "failed" | "stalled" | "sentinel" | "end";

export function sharedListFooter(
  state: SharedKindState<unknown>,
  visible: number,
  stallPages = STALL_PAGES,
): SharedListFooter {
  if (state.status === "more") return "looking";
  if (state.status === "error") return state.failedFirst ? "none" : "failed";
  if (state.status !== "ready") return "none";
  if (state.cursor === null) return visible > 0 ? "end" : "none";
  return sharedKindStalled(state, stallPages) ? "stalled" : "sentinel";
}

export function createSharedContent<Row extends SharedRow<unknown, unknown>>(
  options: SharedContentOptions<Row>,
): SharedContent<Row> {
  const pageSize = options.pageSize ?? SHARED_PAGE_SIZE;
  const stallPages = options.stallPages ?? STALL_PAGES;
  const store = createStore<SharedContentState<Row>>()(() => ({
    active: "media",
    query: "",
    kinds: { media: idleKind<Row>(), files: idleKind<Row>(), links: idleKind<Row>() },
  }));
  /** Tabs whose newest page should be read again once the read running on them ends. */
  const headStale = new Set<SharedContentKind>();
  const refreshing = new Set<SharedContentKind>();
  const pages = new Map<SharedContentKind, SharedPage<Row>[]>();
  const cursors = new Map<SharedContentKind, (string | null)[]>();
  function rowsOf(loaded: readonly SharedPage<Row>[]): Row[] {
    const rows = new Map<string, Row>();
    for (const page of loaded) for (const row of page.rows) if (!rows.has(row.key)) rows.set(row.key, row);
    return [...rows.values()];
  }

  function patch(kind: SharedContentKind, update: (state: SharedKindState<Row>) => SharedKindState<Row>): void {
    store.setState((state) => ({ kinds: { ...state.kinds, [kind]: update(state.kinds[kind]) } }));
  }

  const busy = (state: SharedKindState<Row>) => state.status === "loading" || state.status === "more";

  async function read(kind: SharedContentKind, first: boolean, previous = false): Promise<void> {
    const before = store.getState().kinds[kind];
    const held = pages.get(kind) ?? [];
    const starts = cursors.get(kind) ?? [null];
    const index = first ? 0 : previous ? before.startPage - 1 : before.startPage + held.length;
    const cursor = first ? null : previous ? starts[index]! : before.cursor;
    patch(kind, state => ({ ...state, status: first ? "loading" : "more", readingPrevious: previous,
      errorCode: null, failedFirst: false }));
    try {
      const page = await options.load(kind, cursor, pageSize);
      const loaded = first ? [page] : previous ? [page, ...held] : [...held, page];
      let startPage = first ? 0 : previous ? index : before.startPage;
      if (loaded.length > SHARED_RETAINED_PAGES) {
        if (previous) loaded.pop(); else { loaded.shift(); startPage++; }
      }
      starts[index] = cursor;
      pages.set(kind, loaded); cursors.set(kind, starts);
      const rows = rowsOf(loaded);
      const known = new Set(before.rows.map(row => row.key));
      const query = store.getState().query;
      patch(kind, state => ({ ...state, rows, startPage, readingPrevious: false,
        cursor: loaded.at(-1)!.next, status: "ready", errorCode: null, failedFirst: false,
        dry: page.rows.some(row => !known.has(row.key) && sharedRowShown(row, query, options.hidden)) ? 0 : state.dry + 1,
      }));
    } catch (error) {
      patch(kind, state => ({ ...state, status: "error", errorCode: commandErrorCode(error), failedFirst: first }));
    }
    if (headStale.delete(kind)) void refreshHead(kind);
  }

  /** Replace the loaded window atomically; cached rows cannot prove that a file still exists. */
  async function refreshHead(kind: SharedContentKind): Promise<void> {
    const before = store.getState().kinds[kind];
    if (before.status === "idle" || before.failedFirst) return;
    if (busy(before) || refreshing.has(kind)) {
      headStale.add(kind);
      return;
    }
    refreshing.add(kind);
    try {
      const loadedPages: SharedPage<Row>[] = [];
      const starts = [...(cursors.get(kind) ?? [null])];
      let cursor: string | null = cursors.get(kind)?.[before.startPage] ?? null;
      const depth = pages.get(kind)?.length ?? 1;
      do {
        const page = await options.load(kind, cursor, pageSize);
        starts[before.startPage + loadedPages.length] = cursor;
        loadedPages.push(page); cursor = page.next;
      } while (cursor !== null && loadedPages.length < depth);
      pages.set(kind, loadedPages); cursors.set(kind, starts);
      const loaded = rowsOf(loadedPages), query = store.getState().query;
      patch(kind, (state) => ({ ...state, rows: loaded, cursor,
        status: "ready", errorCode: null, failedFirst: false,
        dry: loaded.some((row) => sharedRowShown(row, query, options.hidden)) ? 0 : state.dry }));
    } catch {
      // Keep the complete prior window if any page failed.
    } finally {
      refreshing.delete(kind);
      if (headStale.delete(kind)) void refreshHead(kind);
    }
  }

  return {
    store,
    select(kind) {
      store.setState({ active: kind });
      if (store.getState().kinds[kind].status === "idle") void read(kind, true);
    },
    setQuery(query) {
      store.setState((state) => ({
        query,
        // A new search deserves a fresh try in every tab.
        kinds: {
          media: { ...state.kinds.media, dry: 0 },
          files: { ...state.kinds.files, dry: 0 },
          links: { ...state.kinds.links, dry: 0 },
        },
      }));
    },
    loadMore(kind, loadOptions) {
      const state = store.getState().kinds[kind];
      if (busy(state) || refreshing.has(kind) || state.status === "error") return;
      if (state.status === "idle") {
        void read(kind, true);
        return;
      }
      if (state.cursor === null) return;
      if (loadOptions?.force === true) patch(kind, (held) => ({ ...held, dry: 0 }));
      else if (sharedKindStalled(state, stallPages)) return;
      void read(kind, false);
    },
    loadPrevious(kind) {
      const state = store.getState().kinds[kind];
      if (state.startPage === 0 || busy(state) || refreshing.has(kind) || state.status === "error") return;
      void read(kind, false, true);
    },
    retry(kind) {
      const state = store.getState().kinds[kind];
      if (state.status !== "error" || refreshing.has(kind)) return;
      void read(kind, state.failedFirst, state.readingPrevious);
    },
    refreshNewest() {
      for (const kind of SHARED_CONTENT_KINDS) void refreshHead(kind);
    },
  };
}
