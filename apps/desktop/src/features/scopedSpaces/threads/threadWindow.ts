// A thread's retained messages: one bounded, contiguous window over the channel's own window rules
// (`scopedMessageWindow.ts`), with the two things a thread's reads lack. The backend pages a thread
// only from its newest end or below a cursor, and its change notices name no message. So:
//
// - a notice reads from the window's top down until the read meets what is held and has passed the
//   rows the reader sees. Rows further down are stale and read on from there once the reader comes
//   to them;
// - a window over its bound gives up its newest end only where a page ended, and remembers that
//   page's cursor (`starts`), so the rows above read again from it, one page at a time.
//
// One read runs at a time, so no answer meets a window another one changed.

import type { ScopedMessagePageResponse } from "../../../bridge/scopedMessagesBridge";
import {
  combineScopedReads,
  compareScopedPosition,
  emptyScopedWindow,
  markScopedWindowChanged,
  mergeScopedRead,
  SCOPED_MESSAGE_PAGE_LIMIT,
  SCOPED_WINDOW_MAX_ROWS,
  scopedReadConnects,
  scopedRowsStale,
  scopedTrimSide,
  scopedWindowFromRead,
  trimScopedWindow,
  type ScopedMessageWindow,
  type ScopedWindowPins,
  type ScopedWindowRead,
} from "../scopedMessageWindow";
import { nextRequestGeneration } from "../scopedSpaceQueryRuntime";

/** How many messages one thread page reads (a channel page's size). */
export const THREAD_PAGE_LIMIT = SCOPED_MESSAGE_PAGE_LIMIT;
/** The rows kept fresh on each side of the reader's top row. */
const READER_ROWS = 30;
/** Pages read to meet the held rows before the newest ones replace them: the window's own worth. */
const MAX_JOIN_PAGES = SCOPED_WINDOW_MAX_ROWS / THREAD_PAGE_LIMIT;

type PageStatus = "idle" | "loading" | "error";

export interface ThreadWindowState {
  window: ScopedMessageWindow;
  older: PageStatus;
  newer: PageStatus;
}

export interface ThreadWindow {
  getState(): ThreadWindowState;
  subscribe(listener: () => void): () => void;
  /** Reads what the thread's last change may have touched; resolves with the pages it took. */
  refresh(): Promise<number>;
  /** False when there is nothing to load or a page is loading already. */
  loadOlder(): Promise<boolean>;
  loadNewer(): Promise<boolean>;
  /** Shows the newest page again where the window stops short of it. */
  showNewest(): Promise<boolean>;
  /** The reader's top row, or null while the timeline follows the newest message. */
  noteReader(messageId: string | null): void;
  /** Rows a trim keeps (the message being edited). */
  keepRows(messageIds: readonly string[]): void;
}

export function createThreadWindow(
  readPage: (before: string | null, limit: number) => Promise<ScopedMessagePageResponse>,
): ThreadWindow {
  let state: ThreadWindowState = { window: emptyScopedWindow(), older: "idle", newer: "idle" };
  /** Where a read of the window's top starts (the last one), and the page starts above it; null is the newest end. */
  let starts: readonly (string | null)[] = [null];
  let pins: ScopedWindowPins = { reader: null, keep: new Set() };
  let revalidating = false;
  let last: Promise<unknown> = Promise.resolve();
  const listeners = new Set<() => void>();

  function commit(change: Partial<ThreadWindowState>) {
    state = { ...state, ...change };
    for (const listener of [...listeners]) listener();
  }

  function inTurn<T>(task: () => Promise<T>): Promise<T> {
    const run = last.then(task);
    last = run.catch(() => undefined);
    return run;
  }

  async function page(before: string | null, limit = THREAD_PAGE_LIMIT): Promise<ScopedWindowRead> {
    const readAt = nextRequestGeneration();
    // A read from one of the window's starts speaks for everything above its oldest row.
    return { ...(await readPage(before, limit)), reachesNewest: true, readAt };
  }

  function dropNewest(window: ScopedMessageWindow): ScopedMessageWindow {
    const count = window.messages.length;
    let drop = count - trimScopedWindow(window, "newest", pins).messages.length;
    while (drop > 0 && drop < count && window.below[drop - 1] === null) drop += 1;
    const pinned = window.messages.slice(0, drop).some(
      (message) => message.messageId === pins.reader || pins.keep.has(message.messageId));
    if (drop === 0 || drop === count || pinned) return window;
    // The cut itself starts the new top; above it, starts about a page apart are enough.
    const above: string[] = [];
    let from = 0;
    window.below.slice(0, drop).forEach((cursor, index) => {
      if (cursor === null || (index < drop - 1 && index + 1 - from < THREAD_PAGE_LIMIT)) return;
      above.push(cursor);
      from = index + 1;
    });
    starts = [...starts, ...above];
    return {
      ...window,
      messages: window.messages.slice(drop),
      readAt: window.readAt.slice(drop),
      below: window.below.slice(drop),
      hasNewer: true,
    };
  }

  function bounded(window: ScopedMessageWindow): ScopedMessageWindow {
    return scopedTrimSide(window, pins.reader) === "newest"
      ? dropNewest(window)
      : trimScopedWindow(window, "oldest", pins);
  }

  function readerIndex(): number {
    return pins.reader === null ? -1
      : state.window.messages.findIndex((message) => message.messageId === pins.reader);
  }

  function readerStale(): boolean {
    const index = readerIndex();
    return index >= 0 && scopedRowsStale(state.window, index, READER_ROWS, READER_ROWS);
  }

  /** Reads down from the window's top, or on from its first stale row, past the rows the reader sees. */
  async function freshen(fromTop: boolean): Promise<number> {
    const { window } = state;
    const index = readerIndex();
    const seen = index < 0 ? null : window.messages[Math.min(index + READER_ROWS, window.messages.length - 1)];
    const stale = window.readAt.findIndex((readAt) => readAt < window.changedAt);
    const edge = fromTop || stale <= 0 ? null : window.below[stale - 1];
    // Reading on from a fresh row: that row, unchanged, is the top of what the read speaks for.
    const reads: ScopedWindowRead[] = edge === null ? [] : [{
      messages: [window.messages[stale - 1]], below: [edge], nextCursor: edge,
      reachesNewest: false, readAt: Number.POSITIVE_INFINITY,
    }];
    const kind = edge === null ? "newest" : "around";
    let before = edge ?? starts[starts.length - 1];
    for (let pages = 1; ; pages += 1) {
      const next = await page(before);
      reads.push(next);
      const read = combineScopedReads(reads);
      const joined = scopedReadConnects(window, read, kind);
      const oldest = read.messages.at(-1);
      const passed = seen === null || (oldest !== undefined && compareScopedPosition(oldest, seen) <= 0);
      if (next.nextCursor !== null && !(joined ? passed : pages >= MAX_JOIN_PAGES)) {
        before = next.nextCursor;
        continue;
      }
      const merged = joined ? mergeScopedRead(window, read, kind) : scopedWindowFromRead(read, window.changedAt);
      commit({ window: bounded({ ...merged, hasNewer: starts.length > 1 }) });
      return pages;
    }
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    refresh: () =>
      inTurn(() => {
        commit({ window: markScopedWindowChanged(state.window, nextRequestGeneration()) });
        return freshen(true);
      }),
    loadOlder() {
      if (state.older === "loading" || state.window.nextCursor === null) return Promise.resolve(false);
      commit({ older: "loading" });
      return inTurn(async () => {
        const cursor = state.window.nextCursor;
        if (cursor === null) {
          commit({ older: "idle" });
          return false;
        }
        try {
          const read = { ...(await page(cursor)), reachesNewest: false };
          const merged = mergeScopedRead(state.window, read, "older");
          commit({ window: pins.reader === null ? merged : dropNewest(merged), older: "idle" });
        } catch {
          commit({ older: "error" });
        }
        return true;
      });
    },
    loadNewer() {
      if (state.newer === "loading" || starts.length === 1) return Promise.resolve(false);
      commit({ newer: "loading" });
      return inTurn(async () => {
        if (starts.length === 1) {
          commit({ newer: "idle" });
          return false;
        }
        try {
          const reads: ScopedWindowRead[] = [];
          let read: ScopedWindowRead;
          let before = starts[starts.length - 2];
          do {
            // One row more than a page: it meets the window's own top row.
            reads.push(await page(before, THREAD_PAGE_LIMIT + 1));
            read = combineScopedReads(reads);
            before = read.nextCursor;
          } while (!scopedReadConnects(state.window, read, "newest"));
          starts = starts.slice(0, -1);
          const merged = { ...mergeScopedRead(state.window, read, "newest"), hasNewer: starts.length > 1 };
          commit({ window: trimScopedWindow(merged, "oldest", pins), newer: "idle" });
        } catch {
          commit({ newer: "error" });
        }
        return true;
      });
    },
    showNewest() {
      if (starts.length === 1) return Promise.resolve(true);
      return inTurn(async () => {
        try {
          const read = await page(null);
          starts = [null];
          pins = { ...pins, reader: null };
          commit({ window: scopedWindowFromRead(read, state.window.changedAt), older: "idle", newer: "idle" });
          return true;
        } catch {
          return false;
        }
      });
    },
    noteReader(messageId) {
      if (pins.reader === messageId) return;
      pins = { ...pins, reader: messageId };
      if (revalidating || !readerStale()) return;
      revalidating = true;
      void inTurn(async () => {
        revalidating = false;
        if (readerStale()) await freshen(false);
      }).catch(() => undefined);
    },
    keepRows(messageIds) {
      pins = { ...pins, keep: new Set(messageIds) };
    },
  };
}
