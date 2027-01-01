// The reply a reader has begun, per conversation (test round 1, T20). A message row's Reply action
// (the hover toolbar, the context menu, a key on the focused row) calls `begin`; the composer of
// that conversation shows the "Replying to" strip while it holds one, and a send carries it, then
// clears it. Module-level and keyed by conversation, like the drafts, so a channel switch and back
// finds the reply still waiting, and rows and composer never need to know each other.
//
// A row offers Reply only while a composer takes replies for its conversation (`useCanReply`): the
// composer says so while it is mounted and writable (`attach`), so a channel the reader may not
// write in, or a timeline shown without a composer, has no Reply. Bounded: a reply nobody sends is
// forgotten after `MAX_KEPT_REPLIES` newer ones.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ComposerReply } from "./replyModel";

/** How many conversations keep a reply waiting; the oldest goes first. */
export const MAX_KEPT_REPLIES = 50;

export interface ReplyState {
  /** The reply waiting in each conversation. */
  replies: Readonly<Record<string, ComposerReply>>;
  /** How many composers take replies for each conversation now. */
  taking: Readonly<Record<string, number>>;
}

export interface ComposerReplies {
  store: StoreApi<ReplyState>;
  /**
   * Starts answering `reply` in the conversation `key`, replacing any reply waiting there. False
   * (and nothing changes) when no composer takes replies for it.
   */
  begin(key: string, reply: ComposerReply): boolean;
  /** Drops the reply waiting in `key`, if any. */
  clear(key: string): void;
  /** Drops every reply waiting in a conversation whose key starts with `prefix`. */
  clearUnder(prefix: string): void;
  /** A composer that takes replies for `key` is mounted; returns the call that says it is gone. */
  attach(key: string): () => void;
}

function without<Value>(record: Readonly<Record<string, Value>>, key: string): Record<string, Value> {
  const copy = { ...record };
  delete copy[key];
  return copy;
}

export function createComposerReplies(limit: number = MAX_KEPT_REPLIES): ComposerReplies {
  const store = createStore<ReplyState>()(() => ({ replies: {}, taking: {} }));

  return {
    store,
    begin(key, reply) {
      if ((store.getState().taking[key] ?? 0) === 0) return false;
      store.setState((state) => {
        // Without the old one first, the new reply takes the newest place among the kept ones.
        const replies = { ...without(state.replies, key), [key]: reply };
        const keys = Object.keys(replies);
        for (const oldest of keys.slice(0, Math.max(0, keys.length - limit))) delete replies[oldest];
        return { replies };
      });
      return true;
    },
    clear(key) {
      if (store.getState().replies[key] === undefined) return;
      store.setState((state) => ({ replies: without(state.replies, key) }));
    },
    clearUnder(prefix) {
      for (const key of Object.keys(store.getState().replies)) {
        if (key.startsWith(prefix)) store.setState((state) => ({ replies: without(state.replies, key) }));
      }
    },
    attach(key) {
      store.setState((state) => ({ taking: { ...state.taking, [key]: (state.taking[key] ?? 0) + 1 } }));
      let attached = true;
      return () => {
        if (!attached) return;
        attached = false;
        store.setState((state) => {
          const count = (state.taking[key] ?? 0) - 1;
          return { taking: count > 0 ? { ...state.taking, [key]: count } : without(state.taking, key) };
        });
      };
    },
  };
}

/** The app's replies. */
export const composerReplies: ComposerReplies = createComposerReplies();

/** The reply waiting in conversation `key`, or null. */
export function useComposerReply(key: string): ComposerReply | null {
  return useStore(composerReplies.store, (state) => state.replies[key] ?? null);
}

/** Whether a composer takes replies for conversation `key` now. */
export function useCanReply(key: string): boolean {
  return useStore(composerReplies.store, (state) => (state.taking[key] ?? 0) > 0);
}
