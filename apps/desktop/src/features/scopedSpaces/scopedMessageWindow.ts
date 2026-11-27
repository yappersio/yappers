// One channel's retained message window (audit FE-01 and FE-04), as pure functions.
//
// The backend lists a channel's messages newest first in G9 order: `(createdAtMs,
// createOperationId)` of each message's create, which an edit or a delete never moves
// (`hub-app` `scoped_room/projection.rs`, `ScopedRoomUseCases::messages`). Every read is
// therefore authoritative for one contiguous range of positions, and merging it into the
// window replaces exactly the rows in that range: an edited, deleted, reacted or pinned row
// takes the read's version, a row gone from the range goes, a new one lands in its place.
//
// The window is bounded: at most `SCOPED_WINDOW_MAX_ROWS` rows (twelve pages) and
// `SCOPED_WINDOW_MAX_BYTES` estimated bytes. A trim drops rows at one end only, never near
// the reader's row or a kept row (the message being edited, a highlighted jump target). The
// oldest end is cut where a read handed back a cursor for the rows below that row (`below`),
// so older pages load again from there; a trimmed newest end leaves the window short of the
// newest message (`hasNewer`), and newer rows load again around its top row.
//
// Each row remembers the generation of the read that last returned it (`readAt`); a change
// notice for the channel (`changedAt`) makes every row read before it stale, and the rows
// around the reader are read again when they are stale.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

/** The page size a channel's newest and older pages are read with. */
export const SCOPED_MESSAGE_PAGE_LIMIT = 50;
/** The most rows one channel keeps: twelve pages. */
export const SCOPED_WINDOW_MAX_ROWS = 12 * SCOPED_MESSAGE_PAGE_LIMIT;
/** The most estimated bytes one channel keeps. */
export const SCOPED_WINDOW_MAX_BYTES = 1024 * 1024;
/** A trim never leaves fewer rows than this. */
export const SCOPED_WINDOW_MIN_ROWS = 2 * SCOPED_MESSAGE_PAGE_LIMIT;
/** Rows a trim keeps on each side of the reader's row. */
export const SCOPED_WINDOW_READER_MARGIN = SCOPED_MESSAGE_PAGE_LIMIT;

export interface ScopedMessageWindow {
  /** Newest first, in G9 order. */
  messages: ScopedMessage[];
  /** Per row: the generation of the read that last returned it. */
  readAt: number[];
  /** Per row: a cursor for the rows strictly older than it, where a read ended at it. */
  below: (string | null)[];
  /** The cursor for the rows older than the window; `null` once the channel's start is loaded. */
  nextCursor: string | null;
  /** The window stops short of the newest message. */
  hasNewer: boolean;
  /** The generation of the last change notice: rows read before it may be stale. */
  changedAt: number;
}

/** One read's answer, newest first. */
export interface ScopedWindowRead {
  messages: readonly ScopedMessage[];
  /** Per row, as `ScopedMessageWindow.below`; by default only the oldest row carries `nextCursor`. */
  below?: readonly (string | null)[];
  /** The rows older than the read; `null` when it reached the channel's start. */
  nextCursor: string | null;
  /** Nothing newer than the read exists (a newest page, or a page around a row near the end). */
  reachesNewest: boolean;
  /** The generation the read started at. */
  readAt: number;
}

export type ScopedWindowReadKind = "newest" | "older" | "around";

/** The entry fields a window is kept in (`ScopedChannelMessagesEntry`). */
export interface ScopedWindowFields {
  messages: ScopedMessage[];
  nextCursor: string | null;
  readAt?: readonly number[];
  below?: readonly (string | null)[];
  hasNewer?: boolean;
  changedAt?: number;
}

type Position = Pick<ScopedMessage, "createdAtMs" | "createOperationId">;

export function emptyScopedWindow(): ScopedMessageWindow {
  return { messages: [], readAt: [], below: [], nextCursor: null, hasNewer: false, changedAt: 0 };
}

/** The window an entry holds; rows written without the per-row fields count as never read. */
export function scopedWindowOf(fields: ScopedWindowFields | null | undefined): ScopedMessageWindow {
  if (fields === null || fields === undefined) return emptyScopedWindow();
  const { messages } = fields;
  const aligned = (values: readonly unknown[] | undefined) => values?.length === messages.length;
  return {
    messages,
    readAt: aligned(fields.readAt) ? [...(fields.readAt as number[])] : messages.map(() => 0),
    below: aligned(fields.below)
      ? [...(fields.below as (string | null)[])]
      : messages.map((_, index) => (index === messages.length - 1 ? fields.nextCursor : null)),
    nextCursor: fields.nextCursor,
    hasNewer: fields.hasNewer ?? false,
    changedAt: fields.changedAt ?? 0,
  };
}

/** The window as entry fields. */
export function scopedWindowFields(window: ScopedMessageWindow): Required<ScopedWindowFields> {
  return {
    messages: window.messages,
    nextCursor: window.nextCursor,
    readAt: window.readAt,
    below: window.below,
    hasNewer: window.hasNewer,
    changedAt: window.changedAt,
  };
}

/** G9 order: negative when `a` is older than `b`. Ids are lowercase hex of equal length. */
export function compareScopedPosition(a: Position, b: Position): number {
  if (a.createdAtMs !== b.createdAtMs) return a.createdAtMs < b.createdAtMs ? -1 : 1;
  if (a.createOperationId === b.createOperationId) return 0;
  return a.createOperationId < b.createOperationId ? -1 : 1;
}

function oldestOf(messages: readonly ScopedMessage[]): ScopedMessage | null {
  let oldest: ScopedMessage | null = null;
  for (const message of messages) {
    if (oldest === null || compareScopedPosition(message, oldest) < 0) oldest = message;
  }
  return oldest;
}

function newestOf(messages: readonly ScopedMessage[]): ScopedMessage | null {
  let newest: ScopedMessage | null = null;
  for (const message of messages) {
    if (newest === null || compareScopedPosition(message, newest) > 0) newest = message;
  }
  return newest;
}

/** The range of positions a read speaks for: `null` ends are open. */
function rangeOf(read: ScopedWindowRead): { low: Position | null; high: Position | null } {
  return {
    low: read.nextCursor === null ? null : oldestOf(read.messages),
    high: read.reachesNewest ? null : newestOf(read.messages),
  };
}

/** Consecutive reads (each before the previous one's `nextCursor`) as one read. */
export function combineScopedReads(reads: readonly ScopedWindowRead[]): ScopedWindowRead {
  const messages: ScopedMessage[] = [];
  const below: (string | null)[] = [];
  for (const read of reads) {
    messages.push(...read.messages);
    below.push(...readBelow(read));
  }
  const last = reads[reads.length - 1];
  return {
    messages,
    below,
    nextCursor: last?.nextCursor ?? null,
    reachesNewest: reads[0]?.reachesNewest ?? false,
    readAt: Math.min(...reads.map((read) => read.readAt)),
  };
}

function readBelow(read: ScopedWindowRead): (string | null)[] {
  if (read.below !== undefined && read.below.length === read.messages.length) return [...read.below];
  return read.messages.map((_, index) => (index === read.messages.length - 1 ? read.nextCursor : null));
}

/**
 * Whether a read can be merged without leaving a gap: a newest page must reach the window's
 * newest row (or the channel's start), an older page continues the window's own cursor (the
 * caller checks it), and a page around a row must overlap the window.
 */
export function scopedReadConnects(
  window: ScopedMessageWindow,
  read: ScopedWindowRead,
  kind: ScopedWindowReadKind,
): boolean {
  if (kind === "older") return true;
  const top = newestOf(window.messages);
  const bottom = oldestOf(window.messages);
  if (kind === "newest") {
    if (top === null || read.nextCursor === null) return true;
    const oldest = oldestOf(read.messages);
    return oldest !== null && compareScopedPosition(oldest, top) <= 0;
  }
  if (top === null || bottom === null) return false;
  const { low, high } = rangeOf(read);
  return (low === null || compareScopedPosition(low, top) <= 0) &&
    (high === null || compareScopedPosition(high, bottom) >= 0);
}

/**
 * Merges one read into the window: the rows inside the read's range become the read's rows,
 * the rows outside it stay. Rows a later read already returned stay too (a slow read never
 * puts an older copy over them): the read then applies only below and above them. The caller
 * checks `scopedReadConnects` first.
 */
export function mergeScopedRead(
  window: ScopedMessageWindow,
  read: ScopedWindowRead,
  kind: ScopedWindowReadKind,
): ScopedMessageWindow {
  if (read.messages.length === 0) {
    // An older page whose rows are all hidden still moves the cursor past them.
    if (kind === "older") return { ...window, nextCursor: read.nextCursor };
    // A newest page of an empty channel: nothing is left.
    if (read.nextCursor === null && read.reachesNewest) {
      return { ...emptyScopedWindow(), changedAt: window.changedAt };
    }
    return window;
  }
  const { low, high } = rangeOf(read);
  const incomingBelow = readBelow(read);
  const rows = read.messages.map((message, index) => ({ message, below: incomingBelow[index] }));
  const fresher: ScopedMessage[] = [];
  for (let index = 0; index < window.messages.length; index += 1) {
    const message = window.messages[index];
    if (window.readAt[index] > read.readAt && inRange(message, low, high)) fresher.push(message);
  }
  const lowest = oldestOf(fresher);
  const highest = newestOf(fresher);
  if (lowest === null || highest === null) {
    return mergeRange(window, rows, read.readAt, low, high, read.nextCursor);
  }
  const lower = rows.filter((row) => compareScopedPosition(row.message, lowest) < 0);
  const upper = rows.filter((row) => compareScopedPosition(row.message, highest) > 0);
  let merged = window;
  if (lower.length > 0) {
    const top = newestOf(lower.map((row) => row.message));
    merged = mergeRange(merged, lower, read.readAt, low, top, read.nextCursor);
  }
  if (upper.length > 0) {
    const bottom = oldestOf(upper.map((row) => row.message));
    merged = mergeRange(merged, upper, read.readAt, bottom, high, undefined);
  }
  return merged;
}

function inRange(message: Position, low: Position | null, high: Position | null): boolean {
  return (low === null || compareScopedPosition(message, low) >= 0) &&
    (high === null || compareScopedPosition(message, high) <= 0);
}

/**
 * Replaces the window's rows between `low` and `high` (open at a `null` end) with `rows`.
 * `bottomCursor` is the read's cursor below its oldest row, which becomes the window's own
 * when no row of the window stays below the range (`undefined`: the window's stays).
 */
function mergeRange(
  window: ScopedMessageWindow,
  rows: readonly { message: ScopedMessage; below: string | null }[],
  readAt: number,
  low: Position | null,
  high: Position | null,
  bottomCursor: string | null | undefined,
): ScopedMessageWindow {
  const messages: ScopedMessage[] = [];
  const readAts: number[] = [];
  const below: (string | null)[] = [];
  const keep = (index: number) => {
    messages.push(window.messages[index]);
    readAts.push(window.readAt[index]);
    below.push(window.below[index]);
  };
  const newer: number[] = [];
  const older: number[] = [];
  window.messages.forEach((message, index) => {
    if (high !== null && compareScopedPosition(message, high) > 0) newer.push(index);
    else if (low !== null && compareScopedPosition(message, low) < 0) older.push(index);
  });
  newer.forEach(keep);
  for (const row of rows) {
    messages.push(row.message);
    readAts.push(readAt);
    below.push(row.below);
  }
  older.forEach(keep);
  return {
    messages,
    readAt: readAts,
    below,
    // Rows still below the range keep the window's cursor; otherwise the read's own one holds.
    nextCursor: older.length > 0 || bottomCursor === undefined ? window.nextCursor : bottomCursor,
    // A range open at the top reaches the newest message.
    hasNewer: high === null ? false : window.hasNewer,
    changedAt: window.changedAt,
  };
}

/** A window made of reads alone (a newest page that could not be joined to the old window). */
export function scopedWindowFromRead(read: ScopedWindowRead, changedAt: number): ScopedMessageWindow {
  return {
    messages: [...read.messages],
    readAt: read.messages.map(() => read.readAt),
    below: readBelow(read),
    nextCursor: read.nextCursor,
    hasNewer: !read.reachesNewest,
    changedAt,
  };
}

/** A change notice: every row read before it is stale. */
export function markScopedWindowChanged(
  window: ScopedMessageWindow,
  generation: number,
): ScopedMessageWindow {
  return { ...window, changedAt: Math.max(window.changedAt, generation) };
}

/** Whether a row from `newer` rows above to `older` rows below `index` was read before the last change. */
export function scopedRowsStale(
  window: ScopedMessageWindow,
  index: number,
  newer: number,
  older: number,
): boolean {
  const from = Math.max(0, index - newer);
  const to = Math.min(window.messages.length - 1, index + older);
  for (let at = from; at <= to; at += 1) {
    if (window.readAt[at] < window.changedAt) return true;
  }
  return false;
}

// ---------------------------------------------------------------------------
// The bound.

const sizes = new WeakMap<ScopedMessage, number>();

/**
 * A rough upper estimate of what one row holds in memory: its ids and fields (UTF-16
 * strings), its text, attachments, reactions, reply quote and review. Cached per row object.
 */
export function estimateScopedMessageBytes(message: ScopedMessage): number {
  const cached = sizes.get(message);
  if (cached !== undefined) return cached;
  const text = (value: string | null | undefined) => 2 * (value?.length ?? 0);
  let bytes = 640;
  if (message.content.kind === "available") {
    bytes += text(message.content.text);
    for (const attachment of message.content.attachments) {
      bytes += 160 + text(attachment.fileName) + text(attachment.mediaType);
      bytes += text(attachment.originOperationId);
    }
  }
  for (const reaction of message.reactions) bytes += 48 + text(reaction.emoji);
  if (message.replyTo !== null) {
    bytes += 320 + text(message.replyTo.excerpt) + text(message.replyTo.authorDisplayName);
  }
  if (message.review !== null && message.review !== undefined) {
    bytes +=
      200 +
      message.review.entries.reduce((sum, entry) => sum + 32 + text(entry), 0) +
      message.review.reasons.reduce((sum, reason) => sum + 32 + text(reason), 0);
  }
  sizes.set(message, bytes);
  return bytes;
}

export function retainedScopedBytes(messages: readonly ScopedMessage[]): number {
  let bytes = 0;
  for (const message of messages) bytes += estimateScopedMessageBytes(message);
  return bytes;
}

export interface ScopedWindowBound {
  maxRows: number;
  maxBytes: number;
  minRows: number;
  readerMargin: number;
}

export const SCOPED_WINDOW_BOUND: ScopedWindowBound = {
  maxRows: SCOPED_WINDOW_MAX_ROWS,
  maxBytes: SCOPED_WINDOW_MAX_BYTES,
  minRows: SCOPED_WINDOW_MIN_ROWS,
  readerMargin: SCOPED_WINDOW_READER_MARGIN,
};

/** The rows a trim leaves alone: the reader's top row (with a margin) and named rows. */
export interface ScopedWindowPins {
  reader: string | null;
  keep: ReadonlySet<string>;
}

export const NO_SCOPED_PINS: ScopedWindowPins = { reader: null, keep: new Set() };

export type ScopedTrimSide = "oldest" | "newest";

/** The end farther from the reader: the oldest while the reader follows the newest. */
export function scopedTrimSide(window: ScopedMessageWindow, reader: string | null): ScopedTrimSide {
  if (reader === null) return "oldest";
  const index = window.messages.findIndex((message) => message.messageId === reader);
  if (index < 0) return "oldest";
  return index < window.messages.length / 2 ? "oldest" : "newest";
}

export function scopedWindowOverBound(
  window: ScopedMessageWindow,
  bound: ScopedWindowBound = SCOPED_WINDOW_BOUND,
): boolean {
  return window.messages.length > bound.maxRows || retainedScopedBytes(window.messages) > bound.maxBytes;
}

/** The first and last row index a trim must keep, or null when nothing is pinned. */
function pinnedSpan(
  window: ScopedMessageWindow,
  pins: ScopedWindowPins,
  margin: number,
): { first: number; last: number } | null {
  let first = Number.POSITIVE_INFINITY;
  let last = Number.NEGATIVE_INFINITY;
  window.messages.forEach((message, index) => {
    if (message.messageId === pins.reader) {
      first = Math.min(first, index - margin);
      last = Math.max(last, index + margin);
    } else if (pins.keep.has(message.messageId)) {
      first = Math.min(first, index);
      last = Math.max(last, index);
    }
  });
  return first === Number.POSITIVE_INFINITY ? null : { first: Math.max(0, first), last };
}

/**
 * Trims the window back under its bound from one end. The newest end can be cut anywhere
 * (the window then stops short of the newest message); the oldest end only where a row
 * carries a cursor for what lies below it. Pinned rows and the floor of `minRows` stay, so a
 * window can stay over its bound until the reader moves.
 */
export function trimScopedWindow(
  window: ScopedMessageWindow,
  side: ScopedTrimSide,
  pins: ScopedWindowPins = NO_SCOPED_PINS,
  bound: ScopedWindowBound = SCOPED_WINDOW_BOUND,
): ScopedMessageWindow {
  const count = window.messages.length;
  if (!scopedWindowOverBound(window, bound)) return window;
  const pinned = pinnedSpan(window, pins, bound.readerMargin);
  const sizesOf = window.messages.map(estimateScopedMessageBytes);
  if (side === "newest") {
    // Drop the fewest newest rows that bring both counts under the bound.
    let drop = Math.max(0, count - bound.maxRows);
    let bytes = sizesOf.slice(drop).reduce((sum, size) => sum + size, 0);
    while (bytes > bound.maxBytes && drop < count) {
      bytes -= sizesOf[drop];
      drop += 1;
    }
    drop = Math.min(drop, count - bound.minRows, pinned === null ? count : pinned.first);
    if (drop <= 0) return window;
    return {
      ...window,
      messages: window.messages.slice(drop),
      readAt: window.readAt.slice(drop),
      below: window.below.slice(drop),
      hasNewer: true,
    };
  }
  // Keep the most oldest-end-cut rows that fit, ending at a row with a cursor below it.
  let keep = Math.min(count, bound.maxRows);
  let bytes = sizesOf.slice(0, keep).reduce((sum, size) => sum + size, 0);
  while (bytes > bound.maxBytes && keep > 0) {
    keep -= 1;
    bytes -= sizesOf[keep];
  }
  const floor = Math.max(bound.minRows, pinned === null ? 0 : pinned.last + 1);
  while (keep >= floor && keep > 0 && window.below[keep - 1] === null) keep -= 1;
  if (keep < floor || keep <= 0 || keep >= count) return window;
  return {
    ...window,
    messages: window.messages.slice(0, keep),
    readAt: window.readAt.slice(0, keep),
    below: window.below.slice(0, keep),
    nextCursor: window.below[keep - 1],
  };
}
