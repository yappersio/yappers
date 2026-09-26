// Fetch actions for one channel's paginated message page cache (ADR 0055
// plan slice S7b2a): load the newest page (a refresh merges it into the
// loaded pages), load an older page onto the end of it, and apply a
// mark-read's own local effect to the cached unread count. Follows the same request-generation discipline
// `scopedSpaceQueries.ts`'s own four fetchers use (see
// `scopedSpaceQueryRuntime.ts`'s doc) -- `loadOlderScopedChannelMessages`
// additionally guards against running a second page load while one is
// already in flight or after the last page has already been reached.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedChannelMessages, scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import {
  isLatestGeneration,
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
 * fetched so far replaces it.
 */
export async function loadScopedChannelMessages(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  limit: number = DEFAULT_SCOPED_MESSAGE_PAGE_LIMIT,
): Promise<void> {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const messages = current?.kind === "messages" ? current.messages : [];
  const nextCursor = current?.kind === "messages" ? current.nextCursor : null;
  store.getState().replace(key, {
    kind: "messages",
    spaceId,
    channelId,
    status: messages.length > 0 ? "refreshing" : "loading",
    messages,
    nextCursor,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    let response = await scopedChannelMessages(spaceId, channelId, null, limit);
    if (!isLatestGeneration(store, key, generation)) return;
    let window: ScopedMessage[] = response.messages;
    let merged = mergeNewestPage(messages, nextCursor, window, response.nextCursor);
    // More than a page arrived: fetch older pages until they meet the cached list.
    const budget = Math.ceil(messages.length / limit) + 1;
    for (let page = 0; merged === null && response.nextCursor !== null && page < budget; page += 1) {
      response = await scopedChannelMessages(spaceId, channelId, response.nextCursor, limit);
      if (!isLatestGeneration(store, key, generation)) return;
      window = [...window, ...response.messages];
      merged = mergeNewestPage(messages, nextCursor, window, response.nextCursor);
    }
    const result = merged ?? { messages: window, nextCursor: response.nextCursor };
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "ready",
      messages: result.messages,
      nextCursor: result.nextCursor,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "messages",
      spaceId,
      channelId,
      status: "error",
      messages,
      nextCursor,
      requestGeneration: generation,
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
 * doc) that publishes no invalidation event, so nothing else would ever
 * refresh that count. Guarded the same way a fetch is: the channels entry's
 * generation is captured before the command call, and the patch is skipped
 * if a newer fetch has since replaced that entry (an arriving message could
 * have bumped the count back up in the meantime; this must never clobber
 * that).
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
  if (latest?.kind !== "channels" || latest.requestGeneration !== generation) return;
  store.getState().replace(channelsKey, {
    ...latest,
    channels: latest.channels.map((channel) =>
      channel.channelId === channelId ? { ...channel, unreadCount: 0 } : channel,
    ),
  });
}
