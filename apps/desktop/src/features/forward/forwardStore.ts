// The one forward picker the app shows at a time: a message row, a file's menu or the viewer asks
// for it with what to forward; `ForwardOwner` (mounted once by the app) draws it.

import { create } from "zustand";

import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";
import type { ChatKey } from "../groups/chatModel";
import type { ForwardPayload } from "./forwardModel";

/** The chat a forwarded message comes from. */
export type ForwardOrigin = { kind: "dm"; peerAccountId: string } | { kind: "channel"; spaceId: string; channelId: string };

export interface ForwardRequest {
  /** The account the message belongs to; a switch of account closes the picker. */
  accountId: string;
  origin: ForwardOrigin;
  payload: ForwardPayload;
}

export const forwardStore = create<{
  request: ForwardRequest | null;
  open(request: ForwardRequest): void;
  /** Closes the picker of `request`; one opened since stays. */
  close(request: ForwardRequest): void;
}>((set) => ({
  request: null,
  open: (request) => set({ request }),
  close: (request) => set((state) => (state.request === request ? { request: null } : state)),
}));

/** The chat-lock key of the chat a forward comes from. */
export function forwardOriginKey({ origin }: ForwardRequest): ChatKey {
  return origin.kind === "dm" ? `dm:${origin.peerAccountId}` : `group:${origin.spaceId}`;
}

/** Opens the forward picker for `request`, unless its chat locked while its files were fetched. */
export function openForward(request: ForwardRequest): void {
  if (chatLockHiddenFor(chatLockStore.getState(), forwardOriginKey(request))) return;
  forwardStore.getState().open(request);
}

/** Ends a forward that comes from one of the chats in `keys`, as their lock closes. */
export function closeForwardFrom(keys: ReadonlySet<ChatKey>): void {
  const { request, close } = forwardStore.getState();
  if (request !== null && keys.has(forwardOriginKey(request))) close(request);
}
