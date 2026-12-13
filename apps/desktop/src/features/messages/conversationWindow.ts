import type {
  ConversationAroundResponse,
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";
import { compareDecimalStrings, mergeNewestFirstMessages } from "./messagesModel";

export const CONVERSATION_MAX_LOADED_PAGES = 8;
export const CONVERSATION_MAX_RETAINED_MESSAGES = 800;
/** The most estimated bytes one conversation keeps (audit FE-04, DMs). */
export const CONVERSATION_MAX_RETAINED_BYTES = 2 * 1024 * 1024;
/** A byte trim never leaves fewer rows than one page of the backend's. */
export const CONVERSATION_MIN_RETAINED_MESSAGES = 50;

export interface ConversationWindow {
  mode: "tail" | "archive";
  pages: readonly (readonly ConversationMessageSnapshot[])[];
  messages: readonly ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  /**
   * Per row, by delivery id: the store generation of the read that last returned it (audit FE-01).
   * A row without one counts as read at 0.
   */
  readAt?: ReadonlyMap<string, number>;
  /** The generation of the conversation's last change notice: rows read before it may be stale. */
  changedAt?: number;
}

type Position = Pick<ConversationMessageSnapshot, "createdAtMs" | "archiveSeq">;

/** The page order: creation time, then arrival (archive) sequence; negative when `a` is older. */
export function compareConversationPosition(a: Position, b: Position): number {
  if (a.createdAtMs !== b.createdAtMs) return a.createdAtMs < b.createdAtMs ? -1 : 1;
  return compareDecimalStrings(a.archiveSeq, b.archiveSeq);
}

export function emptyConversationWindow(): ConversationWindow {
  return {
    mode: "tail",
    pages: [],
    messages: [],
    nextBeforeSeq: null,
  };
}

/** A backend-acknowledged deletion also removes a loaded archive row, without moving the reader. */
export function dropDeletedConversationMessage(
  current: ConversationWindow,
  deliveryId: string,
): ConversationWindow {
  if (!current.messages.some((message) => message.deliveryId === deliveryId)) return current;
  return {
    ...current,
    pages: current.pages.map((page) => page.filter((message) => message.deliveryId !== deliveryId)),
    messages: current.messages.filter((message) => message.deliveryId !== deliveryId),
  };
}

/** `readAt` is the generation of the read that returned `page`; `changedAt` the last change notice. */
export function replaceConversationWindow(
  page: ConversationPageResponse,
  readAt = 0,
  changedAt = 0,
): ConversationWindow {
  const rows = deduplicatePage(page.messages);
  return normalizeWindow("tail", [rows], page.nextBeforeSeq, "oldest", {
    readAt: stampRows(undefined, rows, readAt),
    changedAt,
  });
}

/**
 * The window of the page around one message (test round 1, T23, "Show in chat"). While newer
 * messages remain it stands apart from the newest end until newer paging or a jump reaches it.
 */
export function aroundConversationWindow(
  page: ConversationAroundResponse,
  readAt = 0,
  changedAt = 0,
): ConversationWindow {
  const rows = deduplicatePage(page.messages);
  return normalizeWindow(page.hasNewer ? "archive" : "tail", [rows], page.nextBeforeSeq, "oldest", {
    readAt: stampRows(undefined, rows, readAt),
    changedAt,
  });
}

/** Read around the newest loaded DM and keep the contiguous rows above it.
 * As with older paging, evict pages at the end away from the reader. */
export function prependConversationNewer(
  current: ConversationWindow,
  page: ConversationAroundResponse,
  readAt: number,
): ConversationWindow {
  const edge = current.messages[0]?.deliveryId;
  const at = page.messages.findIndex((message) => message.deliveryId === edge);
  if (at < 0 || (at === 0 && page.hasNewer)) return current;
  const newer = page.messages.slice(0, at);
  const pages = newer.length ? [newer, ...current.pages] : current.pages;
  const kept = pages.slice(0, CONVERSATION_MAX_LOADED_PAGES);
  const cursor = kept.length < pages.length ? kept.at(-1)?.at(-1)?.pageCursor ?? null : current.nextBeforeSeq;
  return normalizeWindow(page.hasNewer ? "archive" : "tail", kept, cursor, "oldest", {
    readAt: stampRows(current.readAt, newer, readAt),
    changedAt: current.changedAt ?? 0,
  });
}

export function refreshConversationTail(
  current: ConversationWindow,
  page: ConversationPageResponse,
  readAt = 0,
): ConversationWindow {
  if (current.mode === "archive") return current;
  const changedAt = current.changedAt ?? 0;
  if (current.pages.length === 0) return replaceConversationWindow(page, readAt, changedAt);
  const rows = deduplicatePage(page.messages);
  // A complete read is authoritative, including an empty conversation after deletion.
  if (rows.length === 0) {
    return page.nextBeforeSeq === null ? replaceConversationWindow(page, readAt, changedAt) : current;
  }
  // The refreshed range replaces old rows; history before it stays. A union would resurrect
  // deleted messages. Creation time, then arrival sequence, is the page's order. A read that
  // reaches the conversation's start speaks for all of it.
  const low = page.nextBeforeSeq === null ? null : oldestOf(rows);
  const newestHeld = current.messages[0];
  if (low !== null && newestHeld && compareConversationPosition(newestHeld, low) < 0) {
    return replaceConversationWindow(page, readAt, changedAt);
  }
  const { pages, applied } = replaceRange(current, rows, low, null, readAt);
  return normalizeWindow(
    "tail",
    pages,
    page.nextBeforeSeq === null ? null : current.nextBeforeSeq,
    "oldest",
    { readAt: stampRows(current.readAt, applied, readAt), changedAt },
  );
}

export function appendConversationOlder(
  current: ConversationWindow,
  page: ConversationPageResponse,
  readAt = 0,
): ConversationWindow {
  const knownDeliveryIds = new Set(
    current.messages.map((message) => message.deliveryId),
  );
  const knownArchiveSequences = new Set(
    current.messages.map((message) => message.archiveSeq),
  );
  const older = deduplicatePage(page.messages).filter(
    (message) =>
      !knownDeliveryIds.has(message.deliveryId) &&
      !knownArchiveSequences.has(message.archiveSeq),
  );
  if (older.length === 0) {
    return {
      ...current,
      nextBeforeSeq: page.nextBeforeSeq,
    };
  }
  const pages = [...current.pages, older];
  const overflowedPages =
    pages.length > CONVERSATION_MAX_LOADED_PAGES;
  return normalizeWindow(
    overflowedPages ? "archive" : current.mode,
    overflowedPages
      ? pages.slice(pages.length - CONVERSATION_MAX_LOADED_PAGES)
      : pages,
    page.nextBeforeSeq,
    "newest",
    { readAt: stampRows(current.readAt, older, readAt), changedAt: current.changedAt ?? 0 },
  );
}

/**
 * Merges the page around one DM into the window (audit FE-01): the page speaks for every
 * position from its oldest row (or the conversation's start) to its newest row (or the newest
 * DM), so the window's rows in that range become the page's -- an edit shows, a DM deleted
 * meanwhile goes -- and the rows outside it stay. A re-read never grows the window: what the
 * page holds past the window's ends is left out, so nothing lands below a reader at an archive
 * window's newest end as if it had just arrived, and the window keeps its mode and its cursor.
 * A page that does not overlap the window changes nothing.
 */
export function mergeConversationAround(
  current: ConversationWindow,
  page: ConversationAroundResponse,
  readAt: number,
): ConversationWindow {
  const incoming = deduplicatePage(page.messages);
  const top = newestOf(current.messages);
  const bottom = oldestOf(current.messages);
  const oldest = oldestOf(incoming);
  const newest = newestOf(incoming);
  if (top === null || bottom === null || oldest === null || newest === null) return current;
  const reachesStart = page.nextBeforeSeq === null;
  const low = reachesStart || compareConversationPosition(oldest, bottom) < 0 ? bottom : oldest;
  const high = !page.hasNewer || compareConversationPosition(newest, top) > 0 ? top : newest;
  if (compareConversationPosition(low, high) > 0) return current;
  const { pages, applied } = replaceRange(current, incoming, low, high, readAt);
  return normalizeWindow(
    current.mode,
    pages,
    current.nextBeforeSeq,
    current.mode === "archive" ? "newest" : "oldest",
    { readAt: stampRows(current.readAt, applied, readAt), changedAt: current.changedAt ?? 0 },
  );
}

/**
 * Replaces the window's rows from `low` to `high` (open at a `null` end) with the read's rows
 * there (audit FE-01). A later read wins: where rows a read started after this one already
 * returned lie in the range, the span from the oldest to the newest of them keeps the window's
 * rows, and this read applies only below and above it -- a slow newest page never puts an older
 * copy over what a page around a DM read since, nor brings back a DM that read found deleted.
 * The window's other rows keep their order and pages; a read row lands just before the first
 * kept row older than it, in that row's page. Returns the pages and the rows applied.
 */
function replaceRange(
  current: ConversationWindow,
  incoming: readonly ConversationMessageSnapshot[],
  low: Position | null,
  high: Position | null,
  readAt: number,
): { pages: ConversationMessageSnapshot[][]; applied: ConversationMessageSnapshot[] } {
  const inRange = (row: Position) =>
    (low === null || compareConversationPosition(row, low) >= 0) &&
    (high === null || compareConversationPosition(row, high) <= 0);
  const fresher = current.messages.filter(
    (row) => inRange(row) && (current.readAt?.get(row.deliveryId) ?? 0) > readAt,
  );
  const spanLow = oldestOf(fresher);
  const spanHigh = newestOf(fresher);
  const protectedRow = (row: Position) =>
    spanLow !== null &&
    spanHigh !== null &&
    compareConversationPosition(row, spanLow) >= 0 &&
    compareConversationPosition(row, spanHigh) <= 0;
  const applied = incoming
    .filter((row) => inRange(row) && !protectedRow(row))
    .sort((a, b) => compareConversationPosition(b, a));
  const appliedIds = new Set(applied.map((row) => row.deliveryId));
  const appliedSequences = new Set(applied.map((row) => row.archiveSeq));
  const pages: ConversationMessageSnapshot[][] = current.pages.map(() => []);
  let next = 0;
  current.pages.forEach((rows, index) => {
    for (const row of rows) {
      if (appliedIds.has(row.deliveryId) || appliedSequences.has(row.archiveSeq)) continue;
      if (inRange(row) && !protectedRow(row)) continue;
      while (next < applied.length && compareConversationPosition(applied[next], row) > 0) {
        pages[index].push(applied[next]);
        next += 1;
      }
      pages[index].push(row);
    }
  });
  if (next < applied.length) {
    if (pages.length === 0) pages.push([]);
    pages[pages.length - 1].push(...applied.slice(next));
  }
  return { pages, applied };
}

/** A change notice for the conversation: every row read before `generation` is stale. */
export function markConversationChanged(
  current: ConversationWindow,
  generation: number,
): ConversationWindow {
  return { ...current, changedAt: Math.max(current.changedAt ?? 0, generation) };
}

/** Whether a row from `newer` rows above to `older` below `index` was read before the last change. */
export function conversationRowsStale(
  current: ConversationWindow,
  index: number,
  newer: number,
  older: number,
): boolean {
  const changedAt = current.changedAt ?? 0;
  const from = Math.max(0, index - newer);
  const to = Math.min(current.messages.length - 1, index + older);
  for (let at = from; at <= to; at += 1) {
    if ((current.readAt?.get(current.messages[at].deliveryId) ?? 0) < changedAt) return true;
  }
  return false;
}

const sizes = new WeakMap<ConversationMessageSnapshot, number>();

/**
 * A rough upper estimate of what one row holds in memory: its ids and fields (UTF-16 strings),
 * its text, files, reactions and reply quote. Cached per row object.
 */
export function estimateConversationMessageBytes(message: ConversationMessageSnapshot): number {
  const cached = sizes.get(message);
  if (cached !== undefined) return cached;
  const text = (value: string | null | undefined) => 2 * (value?.length ?? 0);
  let bytes = 640 + text(message.text);
  for (const file of message.attachments) {
    bytes += 200 + text(file.fileName) + text(file.mediaType) + text(file.contentId);
  }
  for (const reaction of message.reactions ?? []) bytes += 48 + text(reaction.emoji);
  if (message.replyTo !== null) bytes += 320 + text(message.replyTo.excerpt);
  sizes.set(message, bytes);
  return bytes;
}

export function retainedConversationBytes(messages: readonly ConversationMessageSnapshot[]): number {
  let bytes = 0;
  for (const message of messages) bytes += estimateConversationMessageBytes(message);
  return bytes;
}

function normalizeWindow(
  mode: ConversationWindow["mode"],
  sourcePages: readonly (readonly ConversationMessageSnapshot[])[],
  nextBeforeSeq: string | null,
  trimEdge: "newest" | "oldest",
  marks: { readAt: ReadonlyMap<string, number>; changedAt: number },
): ConversationWindow {
  const knownDeliveryIds = new Set<string>();
  const knownArchiveSequences = new Set<string>();
  const pages = sourcePages
    .map((page) =>
      page.filter((message) => {
        if (
          knownDeliveryIds.has(message.deliveryId) ||
          knownArchiveSequences.has(message.archiveSeq)
        ) {
          return false;
        }
        knownDeliveryIds.add(message.deliveryId);
        knownArchiveSequences.add(message.archiveSeq);
        return true;
      }),
    )
    .filter((page) => page.length > 0);
  let count = pages.reduce((total, page) => total + page.length, 0);
  let bytes = retainedConversationBytes(pages.flat());
  const over = (rows: number, size: number) =>
    rows > CONVERSATION_MAX_RETAINED_MESSAGES ||
    (size > CONVERSATION_MAX_RETAINED_BYTES && rows > CONVERSATION_MIN_RETAINED_MESSAGES);
  let trimmed = false;
  while (over(count, bytes)) {
    const pageIndex = trimEdge === "newest" ? 0 : pages.length - 1;
    const current = pages[pageIndex];
    if (current === undefined) break;
    // Rows go from the trimmed edge until the count and the bytes are both under the bound.
    let remove = 0;
    let freed = 0;
    while (remove < current.length && over(count - remove, bytes - freed)) {
      const row = trimEdge === "newest" ? current[remove] : current[current.length - 1 - remove];
      freed += estimateConversationMessageBytes(row);
      remove += 1;
    }
    if (remove === current.length) {
      pages.splice(pageIndex, 1);
    } else {
      pages[pageIndex] =
        trimEdge === "newest"
          ? current.slice(remove)
          : current.slice(0, current.length - remove);
    }
    count -= remove;
    bytes -= freed;
    trimmed = true;
  }
  const messages = pages.flat();
  const effectiveMode = trimEdge === "newest" && trimmed ? "archive" : mode;
  const effectiveCursor =
    trimEdge === "oldest" && trimmed
      ? messages.at(-1)?.pageCursor ?? null
      : nextBeforeSeq;
  const readAt = new Map<string, number>();
  for (const message of messages) {
    const at = marks.readAt.get(message.deliveryId);
    if (at !== undefined) readAt.set(message.deliveryId, at);
  }
  return {
    mode: effectiveMode,
    pages,
    messages,
    nextBeforeSeq: effectiveCursor,
    readAt,
    changedAt: marks.changedAt,
  };
}

/** `readAt` with every row of `rows` read at `generation`. */
function stampRows(
  readAt: ReadonlyMap<string, number> | undefined,
  rows: readonly ConversationMessageSnapshot[],
  generation: number,
): Map<string, number> {
  const next = new Map(readAt);
  for (const row of rows) next.set(row.deliveryId, generation);
  return next;
}

function oldestOf(rows: readonly ConversationMessageSnapshot[]): ConversationMessageSnapshot | null {
  let oldest: ConversationMessageSnapshot | null = null;
  for (const row of rows) {
    if (oldest === null || compareConversationPosition(row, oldest) < 0) oldest = row;
  }
  return oldest;
}

function newestOf(rows: readonly ConversationMessageSnapshot[]): ConversationMessageSnapshot | null {
  let newest: ConversationMessageSnapshot | null = null;
  for (const row of rows) {
    if (newest === null || compareConversationPosition(row, newest) > 0) newest = row;
  }
  return newest;
}

function deduplicatePage(
  messages: readonly ConversationMessageSnapshot[],
): ConversationMessageSnapshot[] {
  return mergeNewestFirstMessages([], messages, "replace");
}
