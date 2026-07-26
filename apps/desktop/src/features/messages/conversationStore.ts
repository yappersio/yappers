import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  type ConversationMessageSnapshot,
  type ConversationPageResponse,
  type MarkConversationReadResponse,
} from "../../bridge/backend";
import { compareDecimalStrings } from "./messagesModel";
import {
  appendConversationOlder,
  emptyConversationWindow,
  refreshConversationTail,
  replaceConversationWindow,
  type ConversationWindow,
} from "./conversationWindow";

export interface ConversationEntry {
  revision: number;
  status: "idle" | "loading" | "refreshing" | "ready" | "error";
  errorCode: string | null;
  window: ConversationWindow;
  messages: readonly ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  newestGeneration: number;
  olderGeneration: number;
  readGeneration: number;
  clearGeneration: number;
  older:
    | { status: "idle" }
    | { status: "loading"; generation: number; cursor: string }
    | { status: "error"; cursor: string };
  read:
    | { status: "idle" }
    | { status: "pending"; generation: number; archiveSeq: string }
    | { status: "error"; archiveSeq: string };
  clear:
    | { status: "idle" }
    | { status: "pending"; generation: number }
    | { status: "error"; generation: number };
}

interface ConversationState {
  accountId: string | null;
  entries: Record<string, ConversationEntry>;
  activateAccount(accountId: string): void;
  reset(): void;
  beginNewest(
    key: string,
    strategy: "refresh" | "replace",
  ): number;
  applyNewest(
    key: string,
    generation: number,
    page: ConversationPageResponse,
    strategy: "refresh" | "replace",
  ): boolean;
  failNewest(key: string, generation: number, code: string): boolean;
  beginOlder(key: string, cursor: string): number;
  applyOlder(
    key: string,
    generation: number,
    cursor: string,
    page: ConversationPageResponse,
  ): boolean;
  failOlder(key: string, generation: number, cursor: string): boolean;
  beginRead(key: string, archiveSeq: string): number;
  applyRead(
    key: string,
    generation: number,
    archiveSeq: string,
    response: MarkConversationReadResponse,
  ): boolean;
  failRead(key: string, generation: number, archiveSeq: string): boolean;
  beginClear(key: string): number;
  applyClear(key: string, generation: number, revision: number): boolean;
  failClear(key: string, generation: number): boolean;
}

export type ConversationStore = StoreApi<ConversationState>;

const emptyEntry = (): ConversationEntry => {
  const window = emptyConversationWindow();
  return {
    revision: -1,
    status: "idle",
    errorCode: null,
    window,
    messages: window.messages,
    nextBeforeSeq: window.nextBeforeSeq,
    readThroughSeq: null,
    newestGeneration: 0,
    olderGeneration: 0,
    readGeneration: 0,
    clearGeneration: 0,
    older: { status: "idle" },
    read: { status: "idle" },
    clear: { status: "idle" },
  };
};
const EMPTY_ENTRY = emptyEntry();

export function conversationKey(accountId: string, peerAccountId: string): string {
  return `${accountId}:${peerAccountId}`;
}

export function createConversationStore(): ConversationStore {
  return createStore<ConversationState>()((set, get) => ({
    accountId: null,
    entries: {},
    activateAccount: (accountId) =>
      set((state) =>
        state.accountId === accountId
          ? state
          : { accountId, entries: {} },
      ),
    reset: () => set({ accountId: null, entries: {} }),
    beginNewest: (key, strategy) => {
      const current = get().entries[key] ?? emptyEntry();
      const generation = current.newestGeneration + 1;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            status:
              current.messages.length === 0 ? "loading" : "refreshing",
            errorCode: null,
            newestGeneration: generation,
            olderGeneration:
              strategy === "replace"
                ? current.olderGeneration + 1
                : current.olderGeneration,
            older:
              strategy === "replace" ? { status: "idle" } : current.older,
          },
        },
      }));
      return generation;
    },
    applyNewest: (key, generation, page, strategy) => {
      const current = get().entries[key];
      if (current?.newestGeneration !== generation) return false;
      const window =
        strategy === "replace"
          ? replaceConversationWindow(page)
          : refreshConversationTail(current.window, page);
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: page.revision,
            status: "ready",
            errorCode: null,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              page.readThroughSeq,
            ),
          },
        },
      }));
      return true;
    },
    failNewest: (key, generation, code) => {
      const current = get().entries[key];
      if (current?.newestGeneration !== generation) return false;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            status: current.messages.length === 0 ? "error" : "ready",
            errorCode: code,
          },
        },
      }));
      return true;
    },
    beginOlder: (key, cursor) => {
      const current = get().entries[key] ?? emptyEntry();
      const generation = current.olderGeneration + 1;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            olderGeneration: generation,
            older: { status: "loading", generation, cursor },
          },
        },
      }));
      return generation;
    },
    applyOlder: (key, generation, cursor, page) => {
      const current = get().entries[key];
      if (
        current?.older.status !== "loading" ||
        current.older.generation !== generation ||
        current.older.cursor !== cursor
      ) {
        return false;
      }
      const window = appendConversationOlder(current.window, page);
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: Math.max(current.revision, page.revision),
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              page.readThroughSeq,
            ),
            older: { status: "idle" },
          },
        },
      }));
      return true;
    },
    failOlder: (key, generation, cursor) => {
      const current = get().entries[key];
      if (
        current?.older.status !== "loading" ||
        current.older.generation !== generation ||
        current.older.cursor !== cursor
      ) {
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: { ...current, older: { status: "error", cursor } },
        },
      }));
      return true;
    },
    beginRead: (key, archiveSeq) => {
      const current = get().entries[key] ?? emptyEntry();
      const generation = current.readGeneration + 1;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            readGeneration: generation,
            read: { status: "pending", generation, archiveSeq },
          },
        },
      }));
      return generation;
    },
    applyRead: (key, generation, archiveSeq, response) => {
      const current = get().entries[key];
      if (
        current?.read.status !== "pending" ||
        current.read.generation !== generation ||
        current.read.archiveSeq !== archiveSeq
      ) {
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: Math.max(current.revision, response.revision),
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              response.readThroughSeq,
            ),
            read: { status: "idle" },
          },
        },
      }));
      return true;
    },
    failRead: (key, generation, archiveSeq) => {
      const current = get().entries[key];
      if (
        current?.read.status !== "pending" ||
        current.read.generation !== generation ||
        current.read.archiveSeq !== archiveSeq
      ) {
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: { ...current, read: { status: "error", archiveSeq } },
        },
      }));
      return true;
    },
    beginClear: (key) => {
      const current = get().entries[key] ?? emptyEntry();
      const generation = current.clearGeneration + 1;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            newestGeneration: current.newestGeneration + 1,
            olderGeneration: current.olderGeneration + 1,
            readGeneration: current.readGeneration + 1,
            clearGeneration: generation,
            older: { status: "idle" },
            read: { status: "idle" },
            clear: { status: "pending", generation },
          },
        },
      }));
      return generation;
    },
    applyClear: (key, generation, revision) => {
      const current = get().entries[key];
      if (
        current?.clear.status !== "pending" ||
        current.clear.generation !== generation
      ) {
        return false;
      }
      const window = emptyConversationWindow();
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision,
            status: "ready",
            errorCode: null,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: null,
            clear: { status: "idle" },
          },
        },
      }));
      return true;
    },
    failClear: (key, generation) => {
      const current = get().entries[key];
      if (
        current?.clear.status !== "pending" ||
        current.clear.generation !== generation
      ) {
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            clear: { status: "error", generation },
          },
        },
      }));
      return true;
    },
  }));
}

export const conversationStore = createConversationStore();

export function useConversationEntry(key: string): ConversationEntry {
  return useStore(
    conversationStore,
    (state) => state.entries[key] ?? EMPTY_ENTRY,
  );
}

function furthestSequence(
  current: string | null,
  incoming: string | null,
): string | null {
  if (current === null) return incoming;
  if (incoming === null) return current;
  return compareDecimalStrings(current, incoming) >= 0 ? current : incoming;
}
