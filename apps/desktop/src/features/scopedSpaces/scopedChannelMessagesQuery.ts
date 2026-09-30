// Fetch actions for one channel's paginated message page cache (ADR 0055
// plan slice S7b2a): load the newest page (a refresh merges it into the
// loaded pages), load an older page onto the end of it, and apply a
// mark-read's own local effect to the cached unread count.
//
// The newest page coalesces (MC3 finding F1-a, `coalesceLoad`): one load
// in flight per channel plus one trailing load, and every finished load is
// applied, merged into whatever the entry holds then (an older page the
// reader loaded meanwhile included), so a stream of events never starves
// the view. Only an account switch drops a result.
// `loadOlderScopedChannelMessages` keeps the request-generation guard of
// `scopedSpaceQueries.ts` and refuses a second older load while one runs.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedChannelMessages, scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { id8, TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";

import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import {
  coalesceLoad,
  isLatestGeneration,
  loadInFlight,
  nextRequestGeneration,
  scopedChannelMessagesKey,
  scopedChannelsKey,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

const DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT = 50;

/**
 * Loads (or refreshes) the newest page of a channel's messages. A first load
 * caches the page; a refresh merges the newest page into what is cached
 * (`mergeNewestPage`), so the older pages the reader loaded (and their
 * cursor) survive an invalidation, a send, an edit or a delete. When more
 * than a page arrived since, older pages are fetched until they reach the
 * cached list (at most the loaded window's worth); otherwise the window
 * fetched so far replaces it. Coalesced per channel: a call while a load
 * runs returns that load's promise, which settles after one trailing load.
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
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const account = store.getState().accountId;
  const started = TRACE_LATENCY ? performance.now() : 0;
  const current = store.getState().entries[key];
  const messages = current?.kind === "messages" ? current.messages : [];
  const nextCursor = current?.kind === "messages" ? current.nextCursor : null;
  // The marker keeps an older load's generation (and its `loadingMore`), so neither drops the other.
  if (current?.kind !== "messages") {
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "loading",
      messages,
      nextCursor,
      requestGeneration: nextRequestGeneration(),
      errorCode: null,
    });
  } else if (current.status !== "loadingMore") {
    const status = messages.length > 0 ? "refreshing" : "loading";
    store.getState().replace(key, { ...current, status, errorCode: null });
  }
  const sameAccount = () => store.getState().accountId === account;
  try {
    let response = await scopedChannelMessages(spaceId, channelId, null, limit);
    if (!sameAccount()) return;
    let window: ScopedMessage[] = response.messages;
    let merged = mergeNewestPage(messages, nextCursor, window, response.nextCursor);
    // More than a page arrived: fetch older pages until they meet the cached list.
    const budget = Math.ceil(messages.length / limit) + 1;
    for (let page = 0; merged === null && response.nextCursor !== null && page < budget; page += 1) {
      response = await scopedChannelMessages(spaceId, channelId, response.nextCursor, limit);
      if (!sameAccount()) return;
      window = [...window, ...response.messages];
      merged = mergeNewestPage(messages, nextCursor, window, response.nextCursor);
    }
    if (TRACE_LATENCY) {
      traceLatency("q.resp", { key, newest: id8(window[0]?.createOperationId), ms: performance.now() - started });
    }
    // Applied onto what the entry holds now (an older page may have landed meanwhile).
    const latest = store.getState().entries[key];
    const latestMessages = latest?.kind === "messages" ? latest.messages : messages;
    const latestCursor = latest?.kind === "messages" ? latest.nextCursor : nextCursor;
    const result = mergeNewestPage(latestMessages, latestCursor, window, response.nextCursor) ??
      merged ?? { messages: window, nextCursor: response.nextCursor };
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: latest?.status === "loadingMore" ? "loadingMore" : "ready",
      messages: result.messages,
      nextCursor: result.nextCursor,
      requestGeneration: latest?.requestGeneration ?? nextRequestGeneration(),
      errorCode: null,
    });
    if (TRACE_LATENCY) traceLatency("q.apply", { key, newest: id8(result.messages[0]?.createOperationId) });
  } catch (error) {
    if (!sameAccount()) return;
    const latest = store.getState().entries[key];
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "error",
      messages: latest?.kind === "messages" ? latest.messages : messages,
      nextCursor: latest?.kind === "messages" ? latest.nextCursor : nextCursor,
      requestGeneration: latest?.requestGeneration ?? nextRequestGeneration(),
      errorCode: commandErrorCode(error),
    });
  }
}

/**
 * Merges a refreshed newest-first window into the cached newest-first list
 * (pure). The window is authoritative for its own range (edits, deletions,
 * new messages); the cached messages older than the window's oldest message
 * that the cache also holds are kept, with the cached cursor. A window that
 * reaches the channel's start (`windowCursor` null) is the whole history.
 * Null when the window and the cache do not meet (the gap must be fetched).
 */
export function mergeNewestPage(
  cached: readonly ScopedMessage[],
  cachedCursor: string | null,
  window: readonly ScopedMessage[],
  windowCursor: string | null,
): { messages: ScopedMessage[]; nextCursor: string | null } | null {
  if (cached.length === 0 || windowCursor === null) return { messages: [...window], nextCursor: windowCursor };
  const cachedIndex = new Map(cached.map((message, index) => [message.messageId, index]));
  for (let index = window.length - 1; index >= 0; index -= 1) {
    const overlap = cachedIndex.get(window[index].messageId);
    if (overlap === undefined) continue;
    const inWindow = new Set(window.map((message) => message.messageId));
    const older = cached.slice(overlap + 1).filter((message) => !inWindow.has(message.messageId));
    return { messages: [...window, ...older], nextCursor: cachedCursor };
  }
  return null;
}

/**
 * Appends the next-older page onto the end of an already-loaded newest-first
 * list. A no-op when nothing is cached yet (call `loadScopedChannelMessages`
 * first), the oldest message is already loaded (`nextCursor === null`), or a
 * load for this key is already in flight.
 */
export async function loadOlderScopedChannelMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT,
): Promise<void> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const current = store.getState().entries[key];
  if (
    current?.kind !== "messages" ||
    current.nextCursor === null ||
    current.status === "loading" ||
    current.status === "loadingMore"
  ) {
    return;
  }
  const cursor = current.nextCursor;
  const generation = nextRequestGeneration();
  store.getState().replace(key, { ...current, status: "loadingMore", requestGeneration: generation, errorCode: null });
  try {
    const response = await scopedChannelMessages(spaceId, channelId, cursor, limit);
    if (!isLatestGeneration(store, key, generation)) return;
    const latest = store.getState().entries[key];
    // A newest load that replaced the whole list moved the cursor: this older page no longer joins it.
    if (latest?.kind === "messages" && latest.nextCursor !== cursor) {
      store.getState().replace(key, { ...latest, status: "ready" });
      return;
    }
    const previousMessages = latest?.kind === "messages" ? latest.messages : current.messages;
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "ready",
      messages: [...previousMessages, ...response.messages],
      nextCursor: response.nextCursor,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    // Keeps `current`'s already-loaded messages and cursor: only the older
    // page this call tried to fetch is missing, matching every other
    // fetcher's own "retain prior data, surface the error code" rule (see
    // `scopedSpaceQueries.ts`).
    store.getState().replace(key, {
      ...current,
      status: "error",
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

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
  const generation = before?.kind === "channels" ? before.requestGeneration : null;
  await scopedMarkChannelRead(spaceId, channelId, operationId);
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
