// The DMs of each conversation that a newer Yappers wrote and this build parked (P-FORWARD-COMPAT),
// shown as placeholder lines in the timeline. Read with every newest-page load, so the
// Conversation invalidation that a parked DM raises brings its line, and an update that knows
// the type replays it into the history and drops the line.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  getConversationPlaceholders,
  type ConversationPlaceholderSnapshot,
} from "../../bridge/backend";

const NONE: readonly ConversationPlaceholderSnapshot[] = [];

export interface DmPlaceholderState {
  /** By `conversationKey`, oldest written first; a conversation never read has none. */
  conversations: Readonly<Record<string, readonly ConversationPlaceholderSnapshot[]>>;
  set(key: string, placeholders: readonly ConversationPlaceholderSnapshot[]): void;
}

export type DmPlaceholderStore = StoreApi<DmPlaceholderState>;

export function createDmPlaceholderStore(): DmPlaceholderStore {
  return createStore<DmPlaceholderState>()((set) => ({
    conversations: {},
    set: (key, placeholders) =>
      set((state) => ({ conversations: { ...state.conversations, [key]: placeholders } })),
  }));
}

export const dmPlaceholderStore = createDmPlaceholderStore();

/** The parked DMs of a conversation (`conversationKey`), oldest written first. */
export function useDmPlaceholders(key: string): readonly ConversationPlaceholderSnapshot[] {
  return useStore(dmPlaceholderStore, (state) => state.conversations[key] ?? NONE);
}

/** The latest read per conversation: an older read that answers late never wins. */
const latestRead = new Map<string, number>();
let reads = 0;

/**
 * Reads the parked DMs of the conversation `key` with `peerAccountId`. A failed read keeps what
 * is held (the next newest-page load reads again).
 */
export async function loadDmPlaceholders(
  store: DmPlaceholderStore,
  key: string,
  peerAccountId: string,
): Promise<void> {
  reads += 1;
  const read = reads;
  latestRead.set(key, read);
  try {
    const placeholders = await getConversationPlaceholders(peerAccountId);
    if (latestRead.get(key) !== read) return;
    const sorted = [...placeholders].sort(
      (a, b) => a.createdAtMs - b.createdAtMs || a.deliveryId.localeCompare(b.deliveryId),
    );
    const held = store.getState().conversations[key] ?? NONE;
    if (held.length === 0 && sorted.length === 0) return;
    store.getState().set(key, sorted);
  } catch {
    // What is held stays.
  }
}
