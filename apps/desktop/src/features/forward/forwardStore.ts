// The one forward picker the app shows at a time: a message row, a file's menu or the viewer asks
// for it with what to forward; `ForwardOwner` (mounted once by the app) draws it.

import { create } from "zustand";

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
  close(): void;
}>((set) => ({
  request: null,
  open: (request) => set({ request }),
  close: () => set({ request: null }),
}));

/** Opens the forward picker for `request`. */
export function openForward(request: ForwardRequest): void {
  forwardStore.getState().open(request);
}
