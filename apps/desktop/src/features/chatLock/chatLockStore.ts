// #173: the chat lock as the UI holds it. The backend owns the rows, the gate and the open
// session; this store keeps the newest `ChatLockStatus` (newer by `seq`) and the open
// `ChatLockSession`, whose `chats` are the locked keys while the Locked view is open. It also
// remembers the keys a redacted page or group row has named, so the bell and the palette can keep
// them out after a session closes without asking the host again.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ChatLockSession, ChatLockStatus } from "../../bridge/chatLockBridge";
import type { ChatKey } from "../groups/chatModel";

export interface ChatLockState {
  /** The newest status; `null` until the first one arrives. */
  status: ChatLockStatus | null;
  /** The open Locked chats session; `null` while it is closed. */
  session: ChatLockSession | null;
  /** The locked keys the renderer has seen named by a redacted read. */
  knownLocked: ReadonlySet<ChatKey>;
  applyStatus(status: ChatLockStatus): void;
  applySession(session: ChatLockSession): void;
  markUnreadable(): void;
  /** A redacted page or row named `key` as locked (or no longer locked). */
  noteLocked(key: ChatKey, locked: boolean): void;
}

export type ChatLockStore = StoreApi<ChatLockState>;

export function createChatLockStore(): ChatLockStore {
  return createStore<ChatLockState>()((set, get) => ({
    status: null,
    session: null,
    knownLocked: new Set(),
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
      });
    },
    applySession: (session) => {
      const known = new Set(get().knownLocked);
      for (const key of session.chats) known.add(key);
      set({ status: session.status, session, knownLocked: known });
    },
    markUnreadable: () => {
      if (get().status === null) set({ status: null });
    },
    noteLocked: (key, locked) => {
      const held = get().knownLocked;
      if (held.has(key) === locked) return;
      const known = new Set(held);
      if (locked) known.add(key);
      else known.delete(key);
      set({ knownLocked: known });
    },
  }));
}

/** The app's one chat-lock store. */
export const chatLockStore: ChatLockStore = createChatLockStore();

/** The locked keys known now: the open session's list, else what redacted reads named. */
export function lockedChatKeys(): ReadonlySet<ChatKey> {
  const state = chatLockStore.getState();
  return state.session !== null ? new Set(state.session.chats) : state.knownLocked;
}

/** Whether `key` is locked, whatever the Locked view's state (a notice outlives the view). */
export function chatLockIsLocked(key: ChatKey): boolean {
  const state = chatLockStore.getState();
  return state.session?.chats.includes(key) === true || state.knownLocked.has(key);
}

/** Whether `key` is locked and the Locked view is closed. */
export function chatLockHidesKey(key: ChatKey): boolean {
  const state = chatLockStore.getState();
  if (state.status?.sessionOpen) return false;
  return state.session?.chats.includes(key) === true || state.knownLocked.has(key);
}

/** Whether the Locked chats entry is visible in the Chats header. */
export function chatLockEntryVisible(): boolean {
  return chatLockStore.getState().status?.entryVisible === true;
}

export function useChatLockState(): ChatLockState {
  return useStore(chatLockStore);
}
