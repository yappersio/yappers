// #173: the chat lock as the UI holds it. The backend owns the rows, the gate and the open
// session; this store keeps the newest `ChatLockStatus` (newer by `seq`) and the open
// `ChatLockSession`. The status always names every locked key, so the list, the palette, the bell
// and the badges filter from the first status on, before any redacted read could name one.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ChatLockSession, ChatLockStatus } from "../../bridge/chatLockBridge";
import type { ChatKey } from "../groups/chatModel";

export interface ChatLockState {
  /** The newest status; `null` until the first one arrives. */
  status: ChatLockStatus | null;
  /** The open Locked chats session; `null` while it is closed. */
  session: ChatLockSession | null;
  /** The Chats list shows its Locked view; the route rule reads it. */
  lockedView: boolean;
  applyStatus(status: ChatLockStatus): void;
  applySession(session: ChatLockSession): void;
  setLockedView(open: boolean): void;
}

export type ChatLockStore = StoreApi<ChatLockState>;

export function createChatLockStore(): ChatLockStore {
  return createStore<ChatLockState>()((set, get) => ({
    status: null,
    session: null,
    lockedView: false,
    applyStatus: (status) => {
      const current = get().status;
      if (current !== null && status.seq < current.seq) return;
      const session = get().session;
      set({
        status,
        session:
          status.sessionOpen && session !== null
            ? { ...session, status }
            : status.sessionOpen
              ? session
              : null,
        lockedView: status.sessionOpen ? get().lockedView : false,
      });
    },
    applySession: (session) => {
      set({ status: session.status, session });
    },
    setLockedView: (open) => {
      set({ lockedView: open });
    },
  }));
}

/** The app's one chat-lock store. */
export const chatLockStore: ChatLockStore = createChatLockStore();

/** The locked keys known now, from the status or the open session. */
export function lockedChatKeys(): ReadonlySet<ChatKey> {
  const state = chatLockStore.getState();
  return new Set(state.status?.locked ?? state.session?.chats ?? []);
}

/** Whether `key` is locked, whatever the Locked view's state (a notice outlives the view). */
export function chatLockIsLocked(key: ChatKey): boolean {
  return lockedChatKeys().has(key);
}

/** Whether `key` is hidden from the ordinary surfaces (the list, palette, bell and badges). */
export function chatLockHidesKey(key: ChatKey): boolean {
  return chatLockIsLocked(key);
}

/**
 * The selector behind [`useChatLockHides`]: a key is hidden while it is locked and the Locked
 * chats session is closed. Pure, so the flip can be tested without React.
 */
export function chatLockHiddenFor(
  state: Pick<ChatLockState, "status">,
  key: ChatKey,
): boolean {
  return state.status?.sessionOpen !== true && state.status?.locked.includes(key) === true;
}

/**
 * Whether `key`'s own surface must show the gate now. Subscribes to the store, so a passing gate
 * loads the chat and a closed session draws the gate again without a route change.
 */
export function useChatLockHides(key: ChatKey | null): boolean {
  return useStore(chatLockStore, (state) => key !== null && chatLockHiddenFor(state, key));
}

/** Whether the Locked chats entry is visible in the Chats header. */
export function chatLockEntryVisible(): boolean {
  return chatLockStore.getState().status?.entryVisible === true;
}

export function useChatLockState(): ChatLockState {
  return useStore(chatLockStore);
}
