// Showing one DM in its conversation (test round 1, T23, "Show in chat"): the shared-content panel
// names a message by its delivery id, and the conversation scrolls to it and highlights it for two
// seconds. A message the window already holds only needs the highlight; any other is read with the
// page around it (`get_conversation_page_around`), which replaces the window. Newer messages may
// remain beyond that page: the conversation then stands apart from its newest end (`archive`) and
// offers the way back (`ConversationQueryAdapter.returnToNewest`).
//
// The highlight is one module-level entry, so the panel that asks and the timeline that shows do not
// need to know each other. It is the conversation's key plus the DM, and ends with the timeline's
// own two seconds (`endDmHighlight`).

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import {
  commandErrorCode,
  getConversationPageAround,
  type ConversationAroundResponse,
} from "../../bridge/backend";

import { conversationKey, conversationStore, type ConversationStore } from "./conversationStore";

export type DmShowOutcome =
  /** The DM is on screen and highlighted. */
  | "shown"
  /** This device holds no such DM (cleared, or expired): nothing to show. */
  | "missing"
  | "failed"
  /** A newer jump (or a clear) took over while this one was reading. */
  | "stale";

export interface DmHighlightState {
  /** The conversation (`conversationKey`) and the DM highlighted in it, or none. */
  conversation: string | null;
  deliveryId: string | null;
}

export const dmHighlightStore = createStore<DmHighlightState>()(() => ({ conversation: null, deliveryId: null }));

/** The DM highlighted in a conversation, or null. */
export function useDmHighlight(conversation: string): string | null {
  return useStore(dmHighlightStore, (state) => (state.conversation === conversation ? state.deliveryId : null));
}

/** The timeline's highlight of `deliveryId` ended: only that one is cleared. */
export function endDmHighlight(conversation: string, deliveryId: string): void {
  const held = dmHighlightStore.getState();
  if (held.conversation === conversation && held.deliveryId === deliveryId) {
    dmHighlightStore.setState({ conversation: null, deliveryId: null });
  }
}

export interface DmJumpDependencies {
  store: ConversationStore;
  around(peerAccountId: string, deliveryId: string): Promise<ConversationAroundResponse>;
}

const DEFAULTS: DmJumpDependencies = { store: conversationStore, around: getConversationPageAround };

/**
 * Shows the DM delivered as `deliveryId` in the conversation with `peerAccountId`. `message_history_failed`
 * is the backend saying this device archives no such DM, which reads as `missing`.
 */
export async function showDmMessage(
  accountId: string,
  peerAccountId: string,
  deliveryId: string,
  dependencies: DmJumpDependencies = DEFAULTS,
): Promise<DmShowOutcome> {
  const key = conversationKey(accountId, peerAccountId);
  const { store } = dependencies;
  const highlight = () => dmHighlightStore.setState({ conversation: key, deliveryId });
  if (store.getState().entries[key]?.messages.some((message) => message.deliveryId === deliveryId) === true) {
    highlight();
    return "shown";
  }
  const generation = store.getState().beginNewest(key, "around");
  if (generation === null) return "failed";
  try {
    const page = await dependencies.around(peerAccountId, deliveryId);
    if (!store.getState().applyAround(key, generation, page)) return "stale";
  } catch (error) {
    // Puts the entry back as it was, unless a newer read took it over: a failed jump is the
    // panel's note, not the conversation's.
    if (store.getState().entries[key]?.newestGeneration === generation) store.getState().cancelNewest(key);
    else return "stale";
    return commandErrorCode(error) === "message_history_failed" ? "missing" : "failed";
  }
  highlight();
  return "shown";
}
