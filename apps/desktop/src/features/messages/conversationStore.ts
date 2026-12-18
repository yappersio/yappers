import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  type ConversationAroundResponse,
  type ConversationMessageSnapshot,
  type ConversationPageResponse,
  type MarkConversationReadResponse,
} from "../../bridge/backend";
import { compareDecimalStrings } from "./messagesModel";
import {
  aroundConversationWindow,
  appendConversationOlder,
  prependConversationNewer,
  emptyConversationWindow,
  dropDeletedConversationMessage,
  markConversationChanged,
  mergeConversationAround,
  refreshConversationTail,
  replaceConversationWindow,
  type ConversationWindow,
} from "./conversationWindow";

type NewestStrategy = "refresh" | "replace" | "around" | "newer";

export interface ConversationEntry {
  revision: number;
  /** #173: the chat is locked and the Locked view is closed. */
  locked: boolean;
  status: "idle" | "loading" | "refreshing" | "ready" | "error";
  errorCode: string | null;
  window: ConversationWindow;
  messages: readonly ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  readThroughCreatedAtMs: number | null;
  newestGeneration: number;
  newestStrategy: NewestStrategy | null;
  newestFailureStrategy: NewestStrategy | null;
  newestInvalidationRevision: number;
  olderGeneration: number;
  readGeneration: number;
  clearGeneration: number;
  older:
    | { status: "idle" }
    | { status: "loading"; generation: number; cursor: string }
    | { status: "error"; cursor: string; code: string };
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
  /** An open reader pins its window; release is idempotent and account-scoped. */
  retain(key: string): () => void;
  applyDeletedMessage(accountId: string, peerAccountId: string, deliveryId: string): boolean;
  beginNewest(
    key: string,
    strategy: NewestStrategy,
    invalidationRevision?: number,
  ): number | null;
  applyNewest(
    key: string,
    generation: number,
    page: ConversationPageResponse,
    strategy: "refresh" | "replace",
  ): boolean;
  /** A jump replaces the window. Forward paging extends the same window. */
  applyAround(
    key: string,
    generation: number,
    page: ConversationAroundResponse,
  ): boolean;
  applyReactionTarget(
    key: string, expected: ConversationEntry, deliveryId: string, page: ConversationAroundResponse,
  ): boolean;
  /**
   * A change notice for the conversation (audit FE-01): every loaded row read before it is stale,
   * so the rows around the reader are read again (`ConversationQueryAdapter.revalidateReader`).
   */
  markChanged(key: string): void;
  /** The generation a read of the rows around one DM starts at; null while a clear is pending. */
  beginRevalidate(key: string): number | null;
  /**
   * Merges the page around one DM, read from `beginRevalidate`'s generation, into the window by
   * position: the rows in its range become its rows, status and loads stay. Refused when the
   * conversation was cleared after the read began.
   */
  applyRevalidation(key: string, generation: number, page: ConversationAroundResponse): boolean;
  failNewest(key: string, generation: number, code: string): boolean;
  cancelNewest(key: string): void;
  cancelOlder(key: string): void;
  beginOlder(key: string, cursor: string): number | null;
  applyOlder(
    key: string,
    generation: number,
    cursor: string,
    page: ConversationPageResponse,
  ): boolean;
  failOlder(
    key: string,
    generation: number,
    cursor: string,
    code: string,
  ): boolean;
  beginRead(key: string, archiveSeq: string): number | null;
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
    locked: false,
    status: "idle",
    errorCode: null,
    window,
    messages: window.messages,
    nextBeforeSeq: window.nextBeforeSeq,
    readThroughSeq: null,
    readThroughCreatedAtMs: null,
    newestGeneration: 0,
    newestStrategy: null,
    newestFailureStrategy: null,
    newestInvalidationRevision: -1,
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

export const CONVERSATION_ROW_BUDGET = 2_000;
export const CONVERSATION_ENTRY_BUDGET = 64;

export function createConversationStore(budget = { rows: CONVERSATION_ROW_BUDGET, entries: CONVERSATION_ENTRY_BUDGET }): ConversationStore {
  const leases = new Map<string, number>();
  const used = new Map<string, number>();
  let clock = 0, epoch = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastOperationId = 0;
  const nextOperationId = () => {
    if (lastOperationId === Number.MAX_SAFE_INTEGER) {
      throw new Error("conversation_operation_id_exhausted");
    }
    lastOperationId += 1;
    return lastOperationId;
  };
  const newEntry = () => ({ ...emptyEntry(), clearGeneration: nextOperationId() });
  const store = createStore<ConversationState>()((set, get) => ({
    accountId: null,
    entries: {},
    activateAccount: (accountId) =>
      set((state) =>
        state.accountId === accountId
          ? state
          : { accountId, entries: {} },
      ),
    reset: () => set({ accountId: null, entries: {} }),
    retain: (key) => {
      const heldEpoch = epoch;
      leases.set(key, (leases.get(key) ?? 0) + 1);
      used.set(key, ++clock);
      let released = false;
      return () => {
        if (released || heldEpoch !== epoch) return;
        released = true;
        const count = (leases.get(key) ?? 1) - 1;
        if (count > 0) leases.set(key, count); else leases.delete(key);
        evict();
      };
    },
    applyDeletedMessage: (accountId, peerAccountId, deliveryId) => {
      if (get().accountId !== accountId) return false;
      const key = conversationKey(accountId, peerAccountId);
      const current = get().entries[key];
      if (current === undefined) return false;
      const window = dropDeletedConversationMessage(current.window, deliveryId);
      if (window === current.window) return false;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            window,
            messages: window.messages,
            newestGeneration: nextOperationId(),
            newestStrategy: null,
            olderGeneration: nextOperationId(),
            older: { status: "idle" },
            status: "ready",
          },
        },
      }));
      return true;
    },
    beginNewest: (key, strategy, invalidationRevision) => {
      const current = get().entries[key] ?? newEntry();
      if (current.clear.status === "pending") return null;
      if (
        invalidationRevision !== undefined &&
        invalidationRevision <= current.newestInvalidationRevision
      ) {
        return null;
      }
      const generation = nextOperationId();
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            status:
              current.messages.length === 0 ? "loading" : "refreshing",
            errorCode: null,
            newestGeneration: generation,
            newestStrategy: strategy,
            newestFailureStrategy: null,
            newestInvalidationRevision: Math.max(
              current.newestInvalidationRevision,
              invalidationRevision ?? -1,
            ),
            olderGeneration:
              strategy !== "refresh"
                ? nextOperationId()
                : current.olderGeneration,
            older:
              strategy !== "refresh" ? { status: "idle" } : current.older,
          },
        },
      }));
      return generation;
    },
    applyNewest: (key, generation, page, strategy) => {
      const current = get().entries[key];
      if (
        current === undefined ||
        current.newestGeneration !== generation ||
        current.newestStrategy !== strategy ||
        (current.status !== "loading" && current.status !== "refreshing")
      ) {
        return false;
      }
      const window =
        strategy === "replace"
          ? replaceConversationWindow(page, generation, current.window.changedAt)
          : refreshConversationTail(current.window, page, generation);
      const frontierChanged =
        current.nextBeforeSeq !== window.nextBeforeSeq;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: page.revision,
            locked: page.locked === true,
            status: "ready",
            errorCode: null,
            newestStrategy: null,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            olderGeneration: frontierChanged
              ? nextOperationId()
              : current.olderGeneration,
            older: frontierChanged ? { status: "idle" } : current.older,
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              page.readThroughSeq,
            ),
            readThroughCreatedAtMs: furthestReadTime(current.readThroughCreatedAtMs, page.readThroughCreatedAtMs),
          },
        },
      }));
      return true;
    },
    applyAround: (key, generation, page) => {
      const current = get().entries[key];
      if (
        current === undefined ||
        current.newestGeneration !== generation ||
        (current.newestStrategy !== "around" && current.newestStrategy !== "newer") ||
        (current.status !== "loading" && current.status !== "refreshing")
      ) {
        return false;
      }
      const window = current.newestStrategy === "newer" && !page.locked
        ? prependConversationNewer(current.window, page, generation)
        : aroundConversationWindow(page, generation, current.window.changedAt);
      if (window === current.window) return get().failNewest(key, generation, "message_history_failed");
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: page.revision,
            locked: page.locked === true,
            status: "ready",
            errorCode: null,
            newestStrategy: null,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            olderGeneration: nextOperationId(),
            older: { status: "idle" },
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              page.readThroughSeq,
            ),
            readThroughCreatedAtMs: furthestReadTime(current.readThroughCreatedAtMs, page.readThroughCreatedAtMs),
          },
        },
      }));
      return true;
    },
    applyReactionTarget: (key, expected, deliveryId, page) => {
      const state = get();
      const current = state.entries[key];
      if (state.accountId === null || !key.startsWith(`${state.accountId}:`) || current === undefined ||
          current.clear.status === "pending" || current.newestGeneration !== expected.newestGeneration ||
          current.olderGeneration !== expected.olderGeneration || current.clearGeneration !== expected.clearGeneration ||
          page.revision < current.revision || page.revision < expected.revision) return false;
      const existing = current.messages.find((row) => row.deliveryId === deliveryId);
      const fresh = page.messages.find((row) => row.deliveryId === deliveryId);
      if (existing === undefined || fresh === undefined || existing.archiveSeq !== fresh.archiveSeq ||
          existing.peerAccountId !== fresh.peerAccountId) return false;
      const pages = current.window.pages.map((rows) => rows.map((row) => row.deliveryId === deliveryId
        ? { ...row, reactions: fresh.reactions ?? [] } : row));
      const window = { ...current.window, pages, messages: pages.flat() };
      set({ entries: { ...state.entries, [key]: {
        ...current, revision: Math.max(current.revision, page.revision), window, messages: window.messages,
      } } });
      return true;
    },
    markChanged: (key) => {
      const current = get().entries[key];
      if (current === undefined) return;
      const window = markConversationChanged(current.window, nextOperationId());
      set((state) => ({ entries: { ...state.entries, [key]: { ...current, window } } }));
    },
    beginRevalidate: (key) => {
      const current = get().entries[key];
      if (current === undefined || current.clear.status === "pending") return null;
      return nextOperationId();
    },
    applyRevalidation: (key, generation, page) => {
      const current = get().entries[key];
      if (
        current === undefined ||
        current.clear.status === "pending" ||
        current.clearGeneration > generation
      ) {
        return false;
      }
      const window = mergeConversationAround(current.window, page, generation);
      if (window === current.window) return false;
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: Math.max(current.revision, page.revision),
            locked: page.locked === true,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: furthestSequence(current.readThroughSeq, page.readThroughSeq),
            readThroughCreatedAtMs: furthestReadTime(
              current.readThroughCreatedAtMs,
              page.readThroughCreatedAtMs,
            ),
          },
        },
      }));
      return true;
    },
    failNewest: (key, generation, code) => {
      const current = get().entries[key];
      if (
        current === undefined ||
        current.newestGeneration !== generation ||
        current.newestStrategy === null ||
        (current.status !== "loading" && current.status !== "refreshing")
      ) {
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            status: current.messages.length === 0 ? "error" : "ready",
            errorCode: code,
            newestFailureStrategy: current.newestStrategy,
            newestStrategy: null,
          },
        },
      }));
      return true;
    },
    cancelNewest: (key) =>
      set((state) => {
        const current = state.entries[key];
        if (current === undefined) return state;
        return {
          entries: {
            ...state.entries,
            [key]: {
              ...current,
              status:
                current.messages.length === 0 ? "idle" : "ready",
              newestGeneration: nextOperationId(),
              newestStrategy: null,
            },
          },
        };
      }),
    cancelOlder: (key) =>
      set((state) => {
        const current = state.entries[key];
        if (current === undefined || current.older.status !== "loading") return state;
        return {
          entries: {
            ...state.entries,
            [key]: { ...current, olderGeneration: nextOperationId(), older: { status: "idle" } },
          },
        };
      }),
    beginOlder: (key, cursor) => {
      const current = get().entries[key] ?? newEntry();
      if (
        current.clear.status === "pending" ||
        current.nextBeforeSeq !== cursor
      ) {
        return null;
      }
      const generation = nextOperationId();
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
      if (current.nextBeforeSeq !== cursor) {
        set((state) => ({
          entries: {
            ...state.entries,
            [key]: {
              ...current,
              olderGeneration: nextOperationId(),
              older: { status: "idle" },
            },
          },
        }));
        return false;
      }
      const window = appendConversationOlder(current.window, page, generation);
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            revision: Math.max(current.revision, page.revision),
            locked: page.locked === true,
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: furthestSequence(
              current.readThroughSeq,
              page.readThroughSeq,
            ),
            readThroughCreatedAtMs: furthestReadTime(current.readThroughCreatedAtMs, page.readThroughCreatedAtMs),
            older: { status: "idle" },
          },
        },
      }));
      return true;
    },
    failOlder: (key, generation, cursor, code) => {
      const current = get().entries[key];
      if (
        current?.older.status !== "loading" ||
        current.older.generation !== generation ||
        current.older.cursor !== cursor
      ) {
        return false;
      }
      if (current.nextBeforeSeq !== cursor) {
        set((state) => ({
          entries: {
            ...state.entries,
            [key]: {
              ...current,
              olderGeneration: nextOperationId(),
              older: { status: "idle" },
            },
          },
        }));
        return false;
      }
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: { ...current, older: { status: "error", cursor, code } },
        },
      }));
      return true;
    },
    beginRead: (key, archiveSeq) => {
      const current = get().entries[key] ?? newEntry();
      if (current.clear.status === "pending") return null;
      const generation = nextOperationId();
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
      const current = get().entries[key] ?? newEntry();
      const generation = nextOperationId();
      set((state) => ({
        entries: {
          ...state.entries,
          [key]: {
            ...current,
            status:
              current.status === "ready" || current.messages.length > 0
                ? "ready"
                : "idle",
            newestGeneration: nextOperationId(),
            newestStrategy: null,
            olderGeneration: nextOperationId(),
            readGeneration: nextOperationId(),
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
            newestGeneration: nextOperationId(),
            newestStrategy: null,
            olderGeneration: nextOperationId(),
            readGeneration: nextOperationId(),
            window,
            messages: window.messages,
            nextBeforeSeq: window.nextBeforeSeq,
            readThroughSeq: null,
            older: { status: "idle" },
            read: { status: "idle" },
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
            status:
              current.status === "ready" || current.messages.length > 0
                ? "ready"
                : "idle",
            newestGeneration: nextOperationId(),
            newestStrategy: null,
            olderGeneration: nextOperationId(),
            readGeneration: nextOperationId(),
            older: { status: "idle" },
            read: { status: "idle" },
            clear: { status: "error", generation },
          },
        },
      }));
      return true;
    },
  }));

  function evict() {
    const state = store.getState();
    const entries = { ...state.entries };
    let rows = Object.values(entries).reduce((sum, entry) => sum + entry.messages.length, 0);
    let count = Object.keys(entries).length;
    let changed = false;
    for (const key of [...used.keys()].sort((a, b) => used.get(a)! - used.get(b)!)) {
      if (rows <= budget.rows && count <= budget.entries) break;
      const entry = entries[key];
      if (!entry || leases.has(key) || entry.status === "loading" || entry.status === "refreshing" ||
        entry.older.status === "loading" || entry.read.status === "pending" || entry.clear.status === "pending") continue;
      rows -= entry.messages.length; count--; changed = true;
      delete entries[key]; used.delete(key);
    }
    if (changed) store.setState({ entries });
  }
  store.subscribe((state, before) => {
    if (state.accountId !== before.accountId) {
      epoch++; leases.clear(); used.clear();
    }
    for (const [key, entry] of Object.entries(state.entries)) {
      if (entry !== before.entries[key]) used.set(key, ++clock);
    }
    // Let notification readers consume a completed page before reclaiming its unleased window.
    if (timer === null) timer = setTimeout(() => { timer = null; evict(); }, 0);
  });
  return store;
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

function furthestReadTime(current: number | null, incoming: number | null | undefined): number | null {
  if (incoming == null || !Number.isSafeInteger(incoming) || incoming < 0) return current;
  return current === null ? incoming : Math.max(current, incoming);
}
