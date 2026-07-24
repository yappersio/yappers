import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  type ConversationMessageSnapshot,
  type ConversationPageResponse,
  type MarkConversationReadResponse,
} from "../../bridge/backend";
import {
  compareDecimalStrings,
  mergeNewestFirstMessages,
} from "./messagesModel";

export interface ConversationEntry {
  revision: number;
  status: "idle" | "loading" | "refreshing" | "ready" | "error";
  errorCode: string | null;
  messages: ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  newestGeneration: number;
  olderGeneration: number;
  readGeneration: number;
  older:
    | { status: "idle" }
    | { status: "loading"; generation: number; cursor: string }
    | { status: "error"; cursor: string };
  read:
    | { status: "idle" }
    | { status: "pending"; generation: number; archiveSeq: string }
    | { status: "error"; archiveSeq: string };
}

interface ConversationState {
  accountId: string | null;
  entries: Record<string, ConversationEntry>;
  activateAccount(accountId: string): void;
  reset(): void;
  beginNewest(key: string): number;
  applyNewest(key: string, generation: number, page: ConversationPageResponse): boolean;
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
}

export type ConversationStore = StoreApi<ConversationState>;

const emptyEntry = (): ConversationEntry => ({
  revision: -1,
  status: "idle",
  errorCode: null,
  messages: [],
  nextBeforeSeq: null,
  readThroughSeq: null,
  newestGeneration: 0,
  olderGeneration: 0,
  readGeneration: 0,
  older: { status: "idle" },
  read: { status: "idle" },
});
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
    beginNewest: (key) => {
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
          },
        },
      }));
      return generation;
    },
    applyNewest: (key, generation, page) => {
      const current = get().entries[key];
      if (current?.newestGeneration !== generation) return false;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: page.revision,
            status: "ready",
            errorCode: null,
            messages: mergeNewestFirstMessages(
              current.messages,
              page.messages,
              current.messages.length === 0 ? "replace" : "newer",
            ),
            nextBeforeSeq:
              current.messages.length === 0
                ? page.nextBeforeSeq
                : current.nextBeforeSeq,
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
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: Math.max(current.revision, page.revision),
            messages: mergeNewestFirstMessages(
              current.messages,
              page.messages,
              "older",
            ),
            nextBeforeSeq: page.nextBeforeSeq,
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
