// This device's calls with each friend, for the conversation's timeline (`docs/design/dm-calls.md`,
// "What the UI learns"): read from the backend's call log when a conversation opens, and grown by
// the `dm-call-ended` event of every call that ends. The log is this device's own and only ever
// appended to, so a read and the events that raced it merge by call id rather than one replacing
// the other.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { dmCallLog, type DmCallLogEntry } from "../../../bridge/dmCallsBridge";

const NO_CALLS: readonly DmCallLogEntry[] = [];

export interface DmCallLogState {
  accountId: string | null;
  /** By the friend's account id, oldest first; a conversation never opened has none. */
  peers: Readonly<Record<string, readonly DmCallLogEntry[]>>;
  /** Forgets every friend's log, for `accountId` (`null`: no account). */
  activateAccount(accountId: string | null): void;
  /** Sets one friend's log, unless the session moved on to another account meanwhile. */
  setPeer(accountId: string, peerAccountId: string, entries: readonly DmCallLogEntry[]): void;
}

export type DmCallLogStore = StoreApi<DmCallLogState>;

export function createDmCallLogStore(): DmCallLogStore {
  return createStore<DmCallLogState>()((set) => ({
    accountId: null,
    peers: {},
    activateAccount: (accountId) => set({ accountId, peers: {} }),
    setPeer: (accountId, peerAccountId, entries) =>
      set((state) =>
        state.accountId === accountId
          ? { peers: { ...state.peers, [peerAccountId]: entries } }
          : state,
      ),
  }));
}

export const dmCallLogStore = createDmCallLogStore();

/** The calls with a friend, oldest first; none until their conversation asked for them. */
export function useDmCallLog(peerAccountId: string): readonly DmCallLogEntry[] {
  return useStore(dmCallLogStore, (state) => state.peers[peerAccountId] ?? NO_CALLS);
}

/** `left` and `right` as one list, oldest first, one entry per call. */
export function mergeCallEntries(
  left: readonly DmCallLogEntry[],
  right: readonly DmCallLogEntry[],
): readonly DmCallLogEntry[] {
  const byCall = new Map<string, DmCallLogEntry>();
  for (const entry of [...left, ...right]) byCall.set(entry.callId, entry);
  return [...byCall.values()].sort(
    (a, b) => a.endedAtMs - b.endedAtMs || a.callId.localeCompare(b.callId),
  );
}

/**
 * Reads the friend's calls from the call log. Calls the events told meanwhile stay, and a failed
 * read keeps what is held (the conversation shows the calls it knows; opening it again reads).
 */
export async function loadDmCallLog(store: DmCallLogStore, peerAccountId: string): Promise<void> {
  const accountId = store.getState().accountId;
  if (accountId === null) return;
  // Held from now on, so an event during the read is kept rather than lost to it.
  const held = store.getState().peers[peerAccountId] ?? NO_CALLS;
  store.getState().setPeer(accountId, peerAccountId, held);
  try {
    const { entries } = await dmCallLog(peerAccountId);
    const now = store.getState().peers[peerAccountId] ?? NO_CALLS;
    store.getState().setPeer(accountId, peerAccountId, mergeCallEntries(now, entries));
  } catch {
    // What is held stays.
  }
}

/** A call ended: its entry joins its friend's log when that log is held (else the read gets it). */
export function recordDmCallEnded(store: DmCallLogStore, entry: DmCallLogEntry): void {
  const state = store.getState();
  const held = state.peers[entry.peerAccountId];
  if (state.accountId === null || held === undefined) return;
  state.setPeer(state.accountId, entry.peerAccountId, mergeCallEntries(held, [entry]));
}
