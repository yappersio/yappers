import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import type { ScopedChannelMessagesEntry, ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { recordInboxChannelRead } from "../../app/notifications/inboxStore";
import { clearSystemNotifications } from "../../bridge/notificationBridge";
// Fetch actions for one channel's message window (ADR 0055 plan slice S7b2a; audit FE-01 and
// FE-04, `scopedMessageWindow.ts`): load the newest page (a refresh merges it into the
// window), load an older page below it, load newer rows above a window that stops short of
// the newest message, show the newest messages again, read again the rows around one changed
// message or around the reader, and apply a mark-read's own local effect to the cached unread
// count.
//
// Every read merges by G9 position, so it replaces exactly the rows of its own range, and every
// merge is followed by a trim back under the window's bound, at the end away from the reader.
// A change notice for the channel (each newest-page load) marks every row read before it stale;
// the newest page is read at once, and the rows around the reader's top row are read again when
// they are stale (`noteScopedReader`), so a change anywhere in the window shows once the reader
// looks at it, at the cost of one bounded read.
//
// The newest page coalesces (MC3 finding F1-a, `coalesceLoad`): one load in flight per channel
// plus one trailing load, and every finished load is applied, merged into whatever the entry
// holds then (an older page the reader loaded meanwhile included), so a stream of events never
// starves the view. Only an account switch drops a result. Older and newer loads keep the
// request-generation guard of `scopedSpaceQueries.ts`, and one of them runs at a time.
//
// A locked group (#173) is not read while its gate is up, and the placeholder rows the host answers
// with while the Locked chats session is closed are never held: a newest load that gets them leaves
// nothing cached, any other read is dropped.

import {
  scopedChannelMessages,
  scopedChannelMessagesAround,
  scopedMarkChannelRead,
} from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { id8, TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";

import {
  combineScopedReads,
  markScopedWindowChanged,
  mergeScopedRead,
  NO_SCOPED_PINS,
  SCOPED_MESSAGE_PAGE_LIMIT,
  scopedReadConnects,
  scopedRowsStale,
  scopedTrimSide,
  scopedWindowFields,
  scopedWindowFromRead,
  scopedWindowOf,
  scopedWindowOverBound,
  trimScopedWindow,
  type ScopedMessageWindow,
  type ScopedWindowPins,
  type ScopedWindowRead,
} from "./scopedMessageWindow";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import {
  coalesceLoad,
  flightOf,
  isLatestGeneration,
  loadInFlight,
  nextRequestGeneration,
  scopedChannelMessagesKey,
  scopedChannelsKey,
} from "./scopedSpaceQueryRuntime";

const DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT = SCOPED_MESSAGE_PAGE_LIMIT;
/** SPC-02: the refusal a member's device gets while it has not exchanged in the Space yet. */
const SCOPED_CHANNEL_CATCHING_UP = "scoped_channel_catching_up";
/** How often a catching-up channel reads again while the first exchange is still on its way. */
export const SCOPED_CATCHING_UP_RETRY_MS = 5_000;
/** Newer rows are read around the window's top row: up to half of this many are newer. */
export const SCOPED_NEWER_READ_LIMIT = 100;
/** The rows read again around the reader's top row: half newer (the screen below it), half older. */
export const SCOPED_READER_READ_LIMIT = 60;
/** The rows read again around one message after the reader edited, deleted, reacted to or pinned it. */
export const SCOPED_TARGET_READ_LIMIT = 40;

// ---------------------------------------------------------------------------
// The reader: the timeline's top row (null while it follows the newest message) and the rows a
// trim must keep (the message being edited, a highlighted jump target), per store and channel.

interface ScopedReaderNote {
  /** A new request to follow the tail supersedes an outstanding quote lookup. */
  newestRequest?: number;
  row: string | null;
  keep: ReadonlySet<string>;
}

const NO_READER: ScopedReaderNote = { row: null, keep: new Set() };
/** Notes kept per store: the channels read most recently. */
const MAX_READER_NOTES = 64;
const readers = new WeakMap<ScopedSpaceQueryStore, Map<string, ScopedReaderNote>>();
/** N1: when each channel's reader rows were last re-read. */
const readerReadAt = new WeakMap<ScopedSpaceQueryStore, Map<string, number>>();

function readerNote(store: ScopedSpaceQueryStore, key: string): ScopedReaderNote {
  return readers.get(store)?.get(key) ?? NO_READER;
}

function setReaderNote(store: ScopedSpaceQueryStore, key: string, note: ScopedReaderNote): void {
  let perStore = readers.get(store);
  if (perStore === undefined) {
    perStore = new Map();
    readers.set(store, perStore);
  }
  perStore.delete(key);
  perStore.set(key, note);
  if (perStore.size > MAX_READER_NOTES) {
    const oldest = perStore.keys().next();
    if (oldest.done !== true) perStore.delete(oldest.value);
  }
}

function pinsOf(store: ScopedSpaceQueryStore, key: string): ScopedWindowPins {
  const note = readers.get(store)?.get(key);
  return note === undefined ? NO_SCOPED_PINS : { reader: note.row, keep: note.keep };
}

/**
 * The reader's top row in a channel's timeline (`HubTimeline`'s `onReaderRow`), or null while
 * the timeline follows the newest message. A window still over its bound is trimmed away from
 * the new row, and stale rows around it are read again.
 */
export function noteScopedReader(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  row: string | null,
): void {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const note = readerNote(store, key);
  if (note.row === row) return;
  setReaderNote(store, key, { ...note, row });
  if (row === null) return;
  const current = messagesEntry(store, key);
  if (current !== null) {
    const window = scopedWindowOf(current);
    if (scopedWindowOverBound(window)) {
      const pins = pinsOf(store, key);
      const bounded = trimScopedWindow(window, scopedTrimSide(window, row), pins);
      if (bounded !== window) writeWindow(store, key, current, bounded);
    }
  }
  void revalidateScopedReaderRows(store, spaceId, channelId);
}

/** Rows a trim keeps while they are shown (the message being edited, a highlighted target). */
export function keepScopedRows(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  messageIds: readonly string[],
): void {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  setReaderNote(store, key, { ...readerNote(store, key), keep: new Set(messageIds) });
}

function messagesEntry(
  store: ScopedSpaceQueryStore,
  key: string,
): ScopedChannelMessagesEntry | null {
  const entry = store.getState().entries[key];
  return entry?.kind === "messages" ? entry : null;
}

/** Whether the group's own surfaces show the lock's gate now. */
function gated(spaceId: string): boolean {
  return chatLockHiddenFor(chatLockStore.getState(), `group:${spaceId}`);
}

/** A page of placeholder rows: the session closed, so what the entry holds goes instead of growing. */
function dropLocked(store: ScopedSpaceQueryStore, key: string, page: { locked?: boolean }): boolean {
  if (page.locked !== true) return false;
  store.getState().remove(key);
  return true;
}

/** Writes a window into the entry it was read from, keeping its status and generation. */
function writeWindow(
  store: ScopedSpaceQueryStore,
  key: string,
  entry: ScopedChannelMessagesEntry,
  window: ScopedMessageWindow,
): void {
  store.getState().replace(key, { ...entry, ...scopedWindowFields(window) });
}

function trimForReader(
  store: ScopedSpaceQueryStore,
  key: string,
  window: ScopedMessageWindow,
): ScopedMessageWindow {
  const pins = pinsOf(store, key);
  return trimScopedWindow(window, scopedTrimSide(window, pins.reader), pins);
}

// ---------------------------------------------------------------------------
// The newest page.

/**
 * Loads (or refreshes) the newest page of a channel's messages; every caller that knows the
 * channel changed calls this (an invalidation, a send, an edit, a delete). A first load caches
 * the page; a refresh marks the window's rows stale, merges the newest page into it (reading
 * older pages until they meet the window when more than a page arrived, at most the window's
 * worth), trims it back under its bound, then reads again the stale rows around the reader. A
 * window that stops short of the newest message reads only the rows around the reader.
 * Coalesced per channel: a call while a load runs asks for one trailing load and settles with it.
 */
export function loadScopedChannelMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT,
): Promise<void> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  if (TRACE_LATENCY) traceLatency("q.start", { key, coalesced: loadInFlight(store, key) });
  return coalesceLoad(store, key, () => loadNewestOnce(store, spaceId, channelId, limit));
}

async function loadNewestOnce(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number,
): Promise<void> {
  if (gated(spaceId)) return;
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const account = store.getState().accountId;
  const started = TRACE_LATENCY ? performance.now() : 0;
  const changedAt = nextRequestGeneration();
  const current = messagesEntry(store, key);
  const changed =
    current === null ? null : markScopedWindowChanged(scopedWindowOf(current), changedAt);
  if (current !== null && changed !== null && changed.hasNewer) {
    // The newest page is not shown: only the rows around the reader are read again.
    writeWindow(store, key, current, changed);
    await revalidateScopedReaderRows(store, spaceId, channelId);
    return;
  }
  // The marker keeps an older load's generation (and its `loadingMore`), so neither drops the other.
  if (current === null || changed === null) {
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "loading",
      messages: [],
      nextCursor: null,
      changedAt,
      requestGeneration: nextRequestGeneration(),
      errorCode: null,
    });
  } else if (current.status !== "loadingMore") {
    // A catching-up entry keeps its quiet status while it reads again, so the view never
    // flashes the empty channel or drops the fallback timer between attempts.
    const status =
      current.status === "catchingUp"
        ? "catchingUp"
        : current.messages.length > 0
          ? "refreshing"
          : "loading";
    store.getState().replace(key, {
      ...current,
      ...scopedWindowFields(changed),
      status,
      errorCode: null,
    });
  } else {
    writeWindow(store, key, current, changed);
  }
  const window = changed ?? scopedWindowOf(null);
  const sameAccount = () => store.getState().accountId === account;
  // The chat locked while the page was read: nothing of it is held, whichever side of the lock
  // the answer comes from.
  const lockedOut = (locked: boolean | undefined) => {
    if (locked !== true && !gated(spaceId)) return false;
    store.getState().remove(key);
    return true;
  };
  try {
    const reads: ScopedWindowRead[] = [];
    const read = async (before: string | null) => {
      const readAt = nextRequestGeneration();
      const response = await scopedChannelMessages(spaceId, channelId, before, limit);
      reads.push({ ...response, reachesNewest: before === null, readAt });
      return response;
    };
    let response = await read(null);
    if (!sameAccount() || lockedOut(response.locked)) return;
    // More than a page arrived: read older pages until they meet the window.
    const budget = Math.ceil(window.messages.length / limit) + 1;
    const joined = () => scopedReadConnects(window, combineScopedReads(reads), "newest");
    for (let page = 0; !joined() && response.nextCursor !== null && page < budget; page += 1) {
      response = await read(response.nextCursor);
      if (!sameAccount() || lockedOut(response.locked)) return;
    }
    const fresh = combineScopedReads(reads);
    if (TRACE_LATENCY) {
      const newest = id8(fresh.messages[0]?.createOperationId);
      traceLatency("q.resp", { key, newest, ms: performance.now() - started });
    }
    // Applied onto what the entry holds now (an older page may have landed meanwhile).
    const latest = messagesEntry(store, key);
    const latestWindow = scopedWindowOf(latest ?? { messages: [], nextCursor: null, changedAt });
    if (latest !== null && latestWindow.hasNewer) {
      // An older page trimmed the newest end meanwhile: the reader paged away from it.
      if (latest.status === "refreshing" || latest.status === "loading") {
        store.getState().replace(key, { ...latest, status: "ready" });
      }
      return;
    }
    const merged = scopedReadConnects(latestWindow, fresh, "newest")
      ? mergeScopedRead(latestWindow, fresh, "newest")
      : scopedWindowFromRead(fresh, latestWindow.changedAt);
    const bounded = trimForReader(store, key, merged);
    const paging = latest?.status === "loadingMore" ? latest.paging : undefined;
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: latest?.status === "loadingMore" ? "loadingMore" : "ready",
      ...scopedWindowFields(bounded),
      ...(paging === undefined ? {} : { paging }),
      requestGeneration: latest?.requestGeneration ?? nextRequestGeneration(),
      errorCode: null,
    });
    if (TRACE_LATENCY) {
      traceLatency("q.apply", { key, newest: id8(bounded.messages[0]?.createOperationId) });
    }
  } catch (error) {
    if (!sameAccount() || lockedOut(false)) return;
    const latest = messagesEntry(store, key);
    const errorCode = commandErrorCode(error);
    // SPC-02: the member's device has not finished its first exchange in the Space, so this
    // channel's scope and grant may still arrive. That is not an error: the view shows the
    // shared catching-up status and reads again.
    if (errorCode === SCOPED_CHANNEL_CATCHING_UP) {
      store.getState().replace(
        key,
        latest === null
          ? {
              kind: "messages",
              spaceId,
              channelId,
              status: "catchingUp",
              messages: [],
              nextCursor: null,
              requestGeneration: nextRequestGeneration(),
              errorCode: null,
            }
          : { ...latest, status: "catchingUp", errorCode: null },
      );
      return;
    }
    store.getState().replace(
      key,
      latest === null
        ? {
            kind: "messages",
            spaceId,
            channelId,
            status: "error",
            messages: [],
            nextCursor: null,
            requestGeneration: nextRequestGeneration(),
            errorCode,
          }
        : { ...latest, status: "error", errorCode },
    );
    return;
  }
  void revalidateScopedReaderRows(store, spaceId, channelId);
}

/**
 * SPC-02: re-reads a catching-up channel's newest page every
 * [`SCOPED_CATCHING_UP_RETRY_MS`] while its entry still says `catchingUp`, in case the Space's
 * first-exchange invalidation was missed. The view starts it only while that phase holds and
 * runs the returned stop on unmount; the query's own coalescing keeps a read already in flight
 * from piling up.
 */
export function retryScopedChannelCatchingUp(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): () => void {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const timer = setInterval(() => {
    if (messagesEntry(store, key)?.status !== "catchingUp") return;
    void loadScopedChannelMessages(store, spaceId, channelId);
  }, SCOPED_CATCHING_UP_RETRY_MS);
  return () => clearInterval(timer);
}

/**
 * The newest `limit` messages of a channel for a reader that only looks at them (the notification
 * watcher). When a change notice refreshes a cached window that shows the newest messages, that
 * window's own load reads the newest page: this waits for it and reads the window, so the notice
 * reads the page once. Otherwise (nothing cached, the reader paged away, the load failed) it
 * reads the page itself. Called while an event is dispatched, it first lets every listener of
 * that event start its loads.
 */
export async function readNewestScopedMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number,
): Promise<ScopedMessage[]> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  await Promise.resolve();
  const flight = flightOf(store, key);
  const cached = messagesEntry(store, key);
  if (flight !== null && cached !== null && !scopedWindowOf(cached).hasNewer) {
    await flight;
    const latest = messagesEntry(store, key);
    if (latest !== null && latest.status !== "error" && latest.status !== "loading" &&
      latest.status !== "catchingUp" && !scopedWindowOf(latest).hasNewer) {
      return latest.messages.slice(0, limit);
    }
  }
  return (await scopedChannelMessages(spaceId, channelId, null, limit)).messages;
}

// ---------------------------------------------------------------------------
// Older and newer pages.

/**
 * Loads the next-older page below the window. A no-op when nothing is cached yet (call
 * `loadScopedChannelMessages` first), the oldest message is already loaded (`nextCursor ===
 * null`), or a load for this key is already in flight. The reader is at the window's oldest
 * end, so a window over its bound gives up rows at its newest end (it then stops short of the
 * newest message, `hasNewer`).
 */
export async function loadOlderScopedChannelMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT,
): Promise<boolean> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const current = messagesEntry(store, key);
  if (
    current === null ||
    current.nextCursor === null ||
    (current.hasNewer && current.status === "refreshing") ||
    current.status === "loading" ||
    current.status === "loadingMore"
  ) {
    return false;
  }
  const cursor = current.nextCursor;
  const generation = nextRequestGeneration();
  store.getState().replace(key, {
    ...current,
    status: "loadingMore",
    paging: "older",
    requestGeneration: generation,
    errorCode: null,
  });
  const readAt = nextRequestGeneration();
  try {
    const response = await scopedChannelMessages(spaceId, channelId, cursor, limit);
    if (!isLatestGeneration(store, key, generation) || dropLocked(store, key, response)) return false;
    const latest = messagesEntry(store, key) ?? current;
    // A newest load that replaced the whole list moved the cursor: this older page no longer joins it.
    if (latest.nextCursor !== cursor) {
      store.getState().replace(key, { ...latest, status: "ready", paging: undefined });
      return false;
    }
    const read: ScopedWindowRead = { ...response, reachesNewest: false, readAt };
    const merged = mergeScopedRead(scopedWindowOf(latest), read, "older");
    const bounded = trimScopedWindow(merged, "newest", pinsOf(store, key));
    store.getState().replace(key, {
      ...latest,
      ...scopedWindowFields(bounded),
      status: "ready",
      paging: undefined,
      requestGeneration: generation,
      errorCode: null,
    });
    return true;
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return false;
    // A newest-page refresh may have landed meanwhile. Keep its live messages and cursor;
    // only the older page this call tried to fetch is missing.
    const latest = messagesEntry(store, key);
    if (latest === null) return false;
    store.getState().replace(key, {
      ...latest,
      status: "error",
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
    return true;
  }
}

/**
 * Loads the rows above a window that stops short of the newest message: the page around its
 * top row, up to half of `SCOPED_NEWER_READ_LIMIT` newer. The reader is at the window's newest
 * end, so a window over its bound gives up rows at its oldest end. A top row the backend no
 * longer holds shows the newest messages again instead.
 */
export async function loadNewerScopedChannelMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<boolean> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const current = messagesEntry(store, key);
  // A window short of the newest message is "refreshing" only while the newest is on its way back.
  if (
    current === null ||
    current.hasNewer !== true ||
    current.status === "loading" ||
    current.status === "loadingMore" ||
    current.status === "refreshing"
  ) {
    return false;
  }
  const top = current.messages[0];
  if (top === undefined) {
    return attachScopedChannelNewest(store, spaceId, channelId);
  }
  const generation = nextRequestGeneration();
  store.getState().replace(key, {
    ...current,
    status: "loadingMore",
    paging: "newer",
    requestGeneration: generation,
    errorCode: null,
  });
  const readAt = nextRequestGeneration();
  try {
    const response = await scopedChannelMessagesAround(
      spaceId,
      channelId,
      top.createOperationId,
      SCOPED_NEWER_READ_LIMIT,
    );
    if (!isLatestGeneration(store, key, generation) || dropLocked(store, key, response)) return false;
    const latest = messagesEntry(store, key) ?? current;
    const window = scopedWindowOf(latest);
    const read: ScopedWindowRead = { ...response, reachesNewest: !response.hasNewer, readAt };
    const bounded = scopedReadConnects(window, read, "around")
      ? trimScopedWindow(mergeScopedRead(window, read, "around"), "oldest", pinsOf(store, key))
      : window;
    const advanced = !bounded.hasNewer || bounded.messages[0]?.createOperationId !== top.createOperationId;
    store.getState().replace(key, {
      ...latest,
      ...scopedWindowFields(bounded),
      status: advanced ? "ready" : "error",
      paging: advanced ? undefined : "newer",
      requestGeneration: generation,
      errorCode: advanced ? null : "scoped_internal",
    });
    // A notice while detached refreshed only the reader's rows, possibly short of the live end.
    if (window.hasNewer && !bounded.hasNewer && bounded.changedAt > readAt) {
      await loadScopedChannelMessages(store, spaceId, channelId);
    }
    return true;
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return false;
    const latest = messagesEntry(store, key);
    if (latest === null) return false;
    const errorCode = commandErrorCode(error);
    if (errorCode === "scoped_not_found") {
      store
        .getState()
        .replace(key, { ...latest, status: "ready", paging: undefined, errorCode: null });
      return attachScopedChannelNewest(store, spaceId, channelId);
    }
    store.getState().replace(key, {
      ...latest,
      status: "error",
      requestGeneration: generation,
      errorCode,
    });
    return true;
  }
}

/** Replace the window only after the requested operation is found and the jump is still current. */
export async function showScopedChannelOperation(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  operation: string,
  isCurrent: () => boolean,
): Promise<"loaded" | "stale" | "missing" | "failed"> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const account = store.getState().accountId;
  const readAt = nextRequestGeneration();
  const newestRequest = readerNote(store, key).newestRequest;
  const stale = () => !isCurrent() || account !== store.getState().accountId ||
    readerNote(store, key).newestRequest !== newestRequest;
  let response;
  try {
    response = await scopedChannelMessagesAround(spaceId, channelId, operation, SCOPED_MESSAGE_PAGE_LIMIT);
  } catch (error) {
    if (stale()) return "stale";
    return commandErrorCode(error) === "scoped_not_found" ? "missing" : "failed";
  }
  const latest = messagesEntry(store, key);
  if (stale() || latest === null || response.locked === true) return "stale";
  if (!response.messages.some((row) => row.createOperationId === operation)) return "missing";
  const read = { ...response, reachesNewest: !response.hasNewer, readAt };
  store.getState().replace(key, {
    ...latest,
    ...scopedWindowFields(scopedWindowFromRead(read, latest.changedAt ?? 0)),
    status: "ready",
    paging: undefined,
    requestGeneration: nextRequestGeneration(),
    errorCode: null,
  });
  return "loaded";
}

/**
 * Shows the newest messages again in a window that stops short of them (the jump to the
 * newest, a send while older messages were shown): the window becomes the newest page. A
 * window already at the newest also cancels any older quote lookup without reloading.
 */
export async function attachScopedChannelNewest(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT,
): Promise<boolean> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const current = messagesEntry(store, key);
  if (current === null) {
    await loadScopedChannelMessages(store, spaceId, channelId, limit);
    const latest = messagesEntry(store, key);
    return latest?.status === "ready" && latest.hasNewer !== true;
  }
  const generation = nextRequestGeneration();
  setReaderNote(store, key, { ...readerNote(store, key), newestRequest: generation });
  if (current.hasNewer !== true) {
    // A concurrent refresh can leave a page in flight even when the tail is attached.
    // Retire its generation and paging state together.
    store.getState().replace(key, {
      ...current,
      status: current.status === "loadingMore" ? "ready" : current.status,
      paging: undefined,
      requestGeneration: generation,
    });
    return true;
  }
  store.getState().replace(key, {
    ...current,
    status: "refreshing",
    paging: undefined,
    requestGeneration: generation,
    errorCode: null,
  });
  const readAt = nextRequestGeneration();
  try {
    const response = await scopedChannelMessages(spaceId, channelId, null, limit);
    if (!isLatestGeneration(store, key, generation) || dropLocked(store, key, response)) return false;
    const latest = messagesEntry(store, key) ?? current;
    const read: ScopedWindowRead = { ...response, reachesNewest: true, readAt };
    const window = scopedWindowFromRead(read, latest.changedAt ?? 0);
    store.getState().replace(key, {
      ...latest,
      ...scopedWindowFields(window),
      status: "ready",
      requestGeneration: generation,
      errorCode: null,
    });
    // A send or notice while detached only marked the old window stale.
    // Now that the tail is attached, let the usual coalesced refresh include it.
    if ((latest.changedAt ?? 0) > readAt) await loadScopedChannelMessages(store, spaceId, channelId, limit);
    return true;
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return false;
    const latest = messagesEntry(store, key);
    if (latest === null) return false;
    store
      .getState()
      .replace(key, { ...latest, status: "error", errorCode: commandErrorCode(error) });
    return false;
  }
}

// ---------------------------------------------------------------------------
// Reading rows again.

/** One message of the window: by its `messageId`, or by the operation that created it. */
export type ScopedWindowTarget = { messageId: string } | { createOperationId: string };

/**
 * After the reader changed one message (an edit, a delete, a reaction, a pin): reads again the
 * rows around it when the newest page does not hold them. Callers read the newest page first
 * (`loadScopedChannelMessages`). A message not in the window, or no longer held, is left alone.
 */
export async function revalidateScopedChannelMessage(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  target: ScopedWindowTarget,
): Promise<void> {
  const current = messagesEntry(store, scopedChannelMessagesKey(spaceId, channelId));
  if (current === null) return;
  const index = current.messages.findIndex((message) =>
    "messageId" in target
      ? message.messageId === target.messageId
      : message.createOperationId === target.createOperationId,
  );
  if (index < 0) return;
  if (current.hasNewer !== true && index < DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT) return;
  const { createOperationId } = current.messages[index];
  await readAround(store, spaceId, channelId, createOperationId, SCOPED_TARGET_READ_LIMIT);
}

/**
 * Reads again the rows around the reader's top row when any of them was read before the
 * channel's last change notice. Coalesced per channel; nothing while the reader follows the
 * newest message (the newest page is read with every notice).
 */
export function revalidateScopedReaderRows(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<void> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  // N1: coalesce bursts but keep the trailing invalidation. The attachment
  // origin and then the completed file may arrive within the same second.
  const account = store.getState().accountId;
  return coalesceLoad(store, `${key}|reader`, async () => {
    if (readerNote(store, key).row === null) return;
    const last = readerReadAt.get(store)?.get(key);
    const gap = last === undefined ? 0 : 1_000 - (Date.now() - last);
    if (gap > 0) await new Promise((resolve) => setTimeout(resolve, Math.min(1_000, gap)));
    if (store.getState().accountId !== account) return;
    const row = readerNote(store, key).row;
    const current = messagesEntry(store, key);
    if (row === null || current === null) return;
    const window = scopedWindowOf(current);
    const index = window.messages.findIndex((message) => message.messageId === row);
    const half = SCOPED_READER_READ_LIMIT / 2;
    if (index < 0 || !scopedRowsStale(window, index, half, half - 1)) return;
    let perStore = readerReadAt.get(store);
    if (perStore === undefined) {
      perStore = new Map();
      readerReadAt.set(store, perStore);
    }
    perStore.set(key, Date.now());
    const { createOperationId } = window.messages[index];
    await readAround(store, spaceId, channelId, createOperationId, SCOPED_READER_READ_LIMIT);
  });
}

/** One page around a message, merged into the window by position; status and generation stay. */
async function readAround(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  createOperationId: string,
  limit: number,
): Promise<void> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const account = store.getState().accountId;
  const readAt = nextRequestGeneration();
  let response;
  try {
    response = await scopedChannelMessagesAround(spaceId, channelId, createOperationId, limit);
  } catch {
    // Gone, or not readable now: the next read of its range tells.
    return;
  }
  if (store.getState().accountId !== account || response.locked === true) return;
  const latest = messagesEntry(store, key);
  if (latest === null) return;
  const window = scopedWindowOf(latest);
  const read: ScopedWindowRead = { ...response, reachesNewest: !response.hasNewer, readAt };
  if (!scopedReadConnects(window, read, "around")) return;
  writeWindow(
    store,
    key,
    latest,
    trimForReader(store, key, mergeScopedRead(window, read, "around")),
  );
}

// ---------------------------------------------------------------------------
// Mark read.

/**
 * Marks a channel read on the backend, then patches the cached channels
 * entry's own `unreadCount` for it to `0` -- `scoped_mark_channel_read` is a
 * local, unsigned, per-device marker (see `state/scoped_spaces.rs`'s own
 * doc) whose only invalidation is the Space list's (MC3 finding F1-c), so
 * the channel list's count is patched here. Guarded the same way a fetch is: the channels entry's
 * generation is captured before the command call, and the patch is skipped
 * if a newer fetch has since replaced that entry (an arriving message could
 * have bumped the count back up in the meantime; this must never clobber
 * that).
 *
 * A channel list fetched while the marker was being written may have counted
 * before the marker landed, and would leave the read channel's circle up
 * (test round 1, T40): a fetch that replaced the entry, or that is still
 * running, is followed by one more, which starts after the marker.
 */
export async function markScopedChannelRead(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  operationId: string,
): Promise<void> {
  const channelsKey = scopedChannelsKey(spaceId);
  const before = store.getState().entries[channelsKey];
  const readAccountId = store.getState().accountId;
  const generation = before?.kind === "channels" ? before.requestGeneration : null;
  await scopedMarkChannelRead(spaceId, channelId, operationId);
  const messages = store.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
  const marked =
    messages?.kind === "messages"
      ? messages.messages.find((message) => message.createOperationId === operationId)
      : null;
  const owner = store.getState().accountId;
  if (owner && owner === readAccountId) {
    void clearSystemNotifications({ accountId: owner, target: { kind: "channel", spaceId, channelId } })
      .catch(() => undefined);
  }
  if (owner && owner === readAccountId && marked)
    recordInboxChannelRead(owner, spaceId, channelId, marked.createdAtMs, operationId);
  if (generation === null) return;
  const latest = store.getState().entries[channelsKey];
  if (latest?.kind !== "channels") return;
  if (latest.requestGeneration === generation) {
    store.getState().replace(channelsKey, {
      ...latest,
      channels: latest.channels.map((channel) =>
        channel.channelId === channelId ? { ...channel, unreadCount: 0 } : channel,
      ),
    });
    if (!loadInFlight(store, channelsKey)) return;
  }
  void fetchScopedSpaceChannels(store, spaceId);
}
