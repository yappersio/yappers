// The last pinned page each chat showed, bounded as an LRU by entries and approximate bytes. The
// pinned strip draws its last page at once when a chat opens again; old chats' pages are dropped.

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { BoundedLruCache } from "../../shared/cache/boundedLruCache";
import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";

export const PINNED_YAPPS_CACHE_MAX_ENTRIES = 16;
export const PINNED_YAPPS_CACHE_MAX_BYTES = 512 * 1024;

const pageBytes = (messages: readonly unknown[]): number => JSON.stringify(messages).length;

const dmPages = new BoundedLruCache<readonly ConversationMessageSnapshot[]>({
  maxEntries: PINNED_YAPPS_CACHE_MAX_ENTRIES,
  maxBytes: PINNED_YAPPS_CACHE_MAX_BYTES,
  sizeOf: pageBytes,
});

const channelPages = new BoundedLruCache<readonly ScopedMessage[]>({
  maxEntries: PINNED_YAPPS_CACHE_MAX_ENTRIES,
  maxBytes: PINNED_YAPPS_CACHE_MAX_BYTES,
  sizeOf: pageBytes,
});

export function dmPinnedPage(peerAccountId: string): readonly ConversationMessageSnapshot[] | undefined {
  return dmPages.get(peerAccountId);
}

export function rememberDmPinnedPage(peerAccountId: string, messages: readonly ConversationMessageSnapshot[]): void {
  if (!chatLockHiddenFor(chatLockStore.getState(), `dm:${peerAccountId}`)) dmPages.set(peerAccountId, messages);
}

export function channelPinnedPage(key: string): readonly ScopedMessage[] | undefined {
  return channelPages.get(key);
}

/** `key` is `<room>:<channel>`. */
export function rememberChannelPinnedPage(key: string, messages: readonly ScopedMessage[]): void {
  if (!chatLockHiddenFor(chatLockStore.getState(), `group:${key.split(":", 1)[0]!}`)) channelPages.set(key, messages);
}

/** Forgets the pages of the chats being locked: DMs by peer, groups by room. */
export function forgetPinnedPages(peers: ReadonlySet<string>, rooms: ReadonlySet<string>): void {
  for (const peer of peers) dmPages.delete(peer);
  for (const key of channelPages.keys()) if (rooms.has(key.split(":", 1)[0]!)) channelPages.delete(key);
}

/** Forgets every pinned page (an account change, or a test). */
export function resetPinnedYappsCache(): void {
  dmPages.clear();
  channelPages.clear();
}

export function pinnedYappsCacheSizes(): { dm: number; channel: number; bytes: number } {
  return { dm: dmPages.size, channel: channelPages.size, bytes: dmPages.bytes + channelPages.bytes };
}
