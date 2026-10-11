import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

import {
  compareScopedPosition,
  emptyScopedWindow,
  estimateScopedMessageBytes,
  markScopedWindowChanged,
  mergeScopedRead,
  retainedScopedBytes,
  SCOPED_MESSAGE_PAGE_LIMIT,
  SCOPED_WINDOW_MAX_BYTES,
  SCOPED_WINDOW_MAX_ROWS,
  scopedReadConnects,
  scopedRowsStale,
  scopedTrimSide,
  scopedWindowFromRead,
  scopedWindowOf,
  trimScopedWindow,
  type ScopedMessageWindow,
  type ScopedWindowRead,
} from "./scopedMessageWindow";

const PAGE = SCOPED_MESSAGE_PAGE_LIMIT;

function id(index: number): string {
  return index.toString(16).padStart(64, "0");
}

function row(index: number, text = `message ${index}`): ScopedMessage {
  return {
    messageId: id(index),
    createOperationId: id(index),
    authorAccountId: "d".repeat(64),
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1_000_000 + index,
    edited: false,
    content: { kind: "available", text, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

/** Rows `from` down to `to`, newest first. */
function rows(from: number, to: number, text?: (index: number) => string): ScopedMessage[] {
  const list: ScopedMessage[] = [];
  for (let index = from; index >= to; index -= 1) list.push(row(index, text?.(index)));
  return list;
}

function read(
  messages: ScopedMessage[],
  nextCursor: string | null,
  readAt: number,
  reachesNewest = false,
): ScopedWindowRead {
  return { messages, nextCursor, reachesNewest, readAt };
}

function indexes(window: ScopedMessageWindow): number[] {
  return window.messages.map((message) => Number.parseInt(message.messageId, 16));
}

/** A channel of `count` rows, oldest first, read the way the backend pages it. */
function channel(count: number, text?: (index: number) => string) {
  let total = count;
  let generation = 0;
  const cursor = (offset: number) => `c${offset}`;
  const offsetOf = (value: string) => Number(value.slice(1));
  const page = (end: number, limit: number, reachesNewest: boolean): ScopedWindowRead => {
    const start = Math.max(0, end - limit);
    generation += 1;
    return read(rows(end, start + 1, text), start > 0 ? cursor(start) : null, generation, reachesNewest);
  };
  return {
    append() {
      total += 1;
    },
    newest: (limit = PAGE) => page(total, limit, true),
    older: (before: string, limit = PAGE) => page(offsetOf(before), limit, false),
    around(index: number, limit: number): ScopedWindowRead {
      const end = Math.min(total, index + Math.floor(limit / 2));
      return page(end, limit, end === total);
    },
  };
}

describe("compareScopedPosition", () => {
  it("orders by creation time, then by the create operation id", () => {
    expect(compareScopedPosition(row(1), row(2))).toBeLessThan(0);
    const tie = { ...row(3), createOperationId: "0".repeat(63) + "a" };
    const later = { ...row(3), createOperationId: "0".repeat(63) + "b" };
    expect(compareScopedPosition(tie, later)).toBeLessThan(0);
    expect(compareScopedPosition(later, later)).toBe(0);
  });
});

describe("mergeScopedRead", () => {
  const base = (messages: ScopedMessage[], nextCursor: string | null): ScopedMessageWindow =>
    scopedWindowOf({ messages, nextCursor });

  it("lets a newest page replace its own range (a message gone from it is gone)", () => {
    const window = base([row(4), row(3), row(2)], "c");
    const merged = mergeScopedRead(window, read([row(5), row(3)], "w", 1, true), "newest");
    expect(indexes(merged)).toEqual([5, 3, 2]);
    expect(merged.nextCursor).toBe("c");
  });

  it("does not join a newest page that stops above the window (a gap)", () => {
    const window = base([row(1)], "c");
    expect(scopedReadConnects(window, read([row(3)], "w", 1, true), "newest")).toBe(false);
    const reaching = read([row(3), row(2), row(1)], "w", 1, true);
    expect(scopedReadConnects(window, reaching, "newest")).toBe(true);
  });

  it("starts fresh without a window", () => {
    const merged = mergeScopedRead(emptyScopedWindow(), read([row(1)], "w", 1, true), "newest");
    expect(indexes(merged)).toEqual([1]);
    expect(merged.nextCursor).toBe("w");
  });

  it("replaces an older row in place with the page around it (an edit, a tombstone)", () => {
    const window = base(rows(10, 1), null);
    const edited = { ...row(4, "new"), edited: true };
    const deleted = { ...row(3), content: { kind: "deleted" as const } };
    const merged = mergeScopedRead(window, read([row(5), edited, deleted, row(2)], "c1", 7), "around");
    expect(indexes(merged)).toEqual([10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
    expect(merged.messages[6]).toBe(edited);
    expect(merged.messages[7]).toBe(deleted);
    expect(merged.readAt.slice(5, 9)).toEqual([7, 7, 7, 7]);
    expect(merged.readAt[0]).toBe(0);
  });

  it("keeps the rows a later read returned (a slow read puts no older copy over them)", () => {
    const later = { ...row(5), content: { kind: "deleted" as const } };
    const window = mergeScopedRead(base(rows(8, 1), null), read([later], "c4", 9), "around");
    const slow = mergeScopedRead(window, read(rows(7, 3), "c2", 3), "around");
    expect(indexes(slow)).toEqual([8, 7, 6, 5, 4, 3, 2, 1]);
    expect(slow.messages[3]).toBe(later);
  });

  it("appends an older page and takes its cursor", () => {
    const merged = mergeScopedRead(base(rows(10, 6), "c5"), read(rows(5, 3), "c2", 1), "older");
    expect(indexes(merged)).toEqual([10, 9, 8, 7, 6, 5, 4, 3]);
    expect(merged.nextCursor).toBe("c2");
    expect(merged.below.at(-1)).toBe("c2");
  });

  it("moves past an older page whose rows are all hidden", () => {
    const merged = mergeScopedRead(base(rows(10, 6), "c5"), read([], "c2", 1), "older");
    expect(indexes(merged)).toEqual([10, 9, 8, 7, 6]);
    expect(merged.nextCursor).toBe("c2");
  });

  it("reaches the newest message with a page around a row near it", () => {
    const window = { ...base(rows(10, 6), "c5"), hasNewer: true };
    const merged = mergeScopedRead(window, read(rows(12, 8), "c7", 1, true), "around");
    expect(indexes(merged)).toEqual([12, 11, 10, 9, 8, 7, 6]);
    expect(merged.hasNewer).toBe(false);
  });
});

describe("staleness", () => {
  it("makes every row read before a change notice stale, and fresh once read again", () => {
    const window = markScopedWindowChanged(scopedWindowFromRead(read(rows(10, 1), null, 1, true), 0), 2);
    expect(scopedRowsStale(window, 5, 2, 2)).toBe(true);
    const fresh = mergeScopedRead(window, read(rows(8, 3), "c", 3), "around");
    expect(scopedRowsStale(fresh, 4, 2, 2)).toBe(false);
    expect(scopedRowsStale(fresh, 0, 1, 1)).toBe(true);
  });
});

describe("trimScopedWindow", () => {
  it("cuts the oldest end only where a row carries a cursor for what lies below it", () => {
    const backend = channel(1_000);
    let window = mergeScopedRead(emptyScopedWindow(), backend.newest(), "newest");
    while (window.messages.length <= SCOPED_WINDOW_MAX_ROWS) {
      window = mergeScopedRead(window, backend.older(window.nextCursor as string), "older");
    }
    const trimmed = trimScopedWindow(window, "oldest");
    expect(trimmed.messages.length).toBe(SCOPED_WINDOW_MAX_ROWS);
    // The cursor left is the one below the new oldest row: the next older page follows it.
    const next = mergeScopedRead(trimmed, backend.older(trimmed.nextCursor as string), "older");
    expect(indexes(next)).toEqual(indexes(next).map((_, at) => 1_000 - at));
  });

  it("keeps the reader's row and its margin, and the rows asked to stay", () => {
    const backend = channel(1_000);
    let window = mergeScopedRead(emptyScopedWindow(), backend.newest(), "newest");
    for (let page = 0; page < 13; page += 1) {
      window = mergeScopedRead(window, backend.older(window.nextCursor as string), "older");
    }
    // 700 rows, 1000 down to 301: a plain trim drops the newest hundred.
    expect(indexes(trimScopedWindow(window, "newest"))[0]).toBe(900);
    const kept = trimScopedWindow(window, "newest", { reader: null, keep: new Set([id(950)]) });
    expect(indexes(kept)[0]).toBe(950);
    expect(kept.hasNewer).toBe(true);
    // The reader's row with its margin reaches the newest end: nothing goes there.
    expect(trimScopedWindow(window, "newest", { reader: id(980), keep: new Set() })).toBe(window);
  });

  it("trims the end away from the reader", () => {
    const window = scopedWindowFromRead(read(rows(100, 1), null, 1, true), 0);
    expect(scopedTrimSide(window, null)).toBe("oldest");
    expect(scopedTrimSide(window, id(90))).toBe("oldest");
    expect(scopedTrimSide(window, id(10))).toBe("newest");
  });
});

describe("FE-04: the window stays bounded across many page loads", () => {
  function expectBounded(window: ScopedMessageWindow) {
    expect(window.messages.length).toBeLessThanOrEqual(SCOPED_WINDOW_MAX_ROWS);
    expect(retainedScopedBytes(window.messages)).toBeLessThanOrEqual(SCOPED_WINDOW_MAX_BYTES);
  }

  it("holds the bound through 900 arrivals at the newest end", () => {
    const backend = channel(100);
    let window = mergeScopedRead(emptyScopedWindow(), backend.newest(), "newest");
    window = mergeScopedRead(window, backend.older(window.nextCursor as string), "older");
    for (let arrival = 0; arrival < 900; arrival += 1) {
      backend.append();
      window = trimScopedWindow(mergeScopedRead(window, backend.newest(), "newest"), "oldest");
      expectBounded(window);
    }
    expect(window.messages[0].messageId).toBe(id(1_000));
    expect(window.nextCursor).not.toBeNull();
  });

  it("holds the bound paging 60 pages up and back down, with no row skipped", () => {
    const backend = channel(5_000);
    let window = mergeScopedRead(emptyScopedWindow(), backend.newest(), "newest");
    for (let page = 0; page < 60; page += 1) {
      const older = backend.older(window.nextCursor as string);
      window = trimScopedWindow(mergeScopedRead(window, older, "older"), "newest");
      expectBounded(window);
    }
    expect(window.hasNewer).toBe(true);
    expect(window.messages.at(-1)?.messageId).toBe(id(5_000 - 61 * PAGE + 1));
    for (let page = 0; page < 200 && window.hasNewer; page += 1) {
      const top = Number.parseInt(window.messages[0].messageId, 16);
      window = trimScopedWindow(mergeScopedRead(window, backend.around(top, 100), "around"), "oldest");
      expectBounded(window);
    }
    expect(window.hasNewer).toBe(false);
    expect(indexes(window)).toEqual(indexes(window).map((_, at) => 5_000 - at));
  });

  it("holds the byte bound for long messages", () => {
    const long = (index: number) => `${index} `.padEnd(4_000, "x");
    const backend = channel(2_000, long);
    let window = mergeScopedRead(emptyScopedWindow(), backend.newest(), "newest");
    for (let page = 0; page < 30; page += 1) {
      const older = backend.older(window.nextCursor as string);
      window = trimScopedWindow(mergeScopedRead(window, older, "older"), "newest");
      expectBounded(window);
    }
    expect(window.messages.length).toBeLessThan(SCOPED_WINDOW_MAX_ROWS);
    expect(estimateScopedMessageBytes(window.messages[0])).toBeGreaterThan(8_000);
  });
});
