export interface MessagesContactIntent {
  kind: "open-message";
  accountId: string;
}

type CanvasContactHandler = (intent: MessagesContactIntent) => boolean;

let active:
  | { ownerAccountId: string; sessionId: number; handle: CanvasContactHandler }
  | null = null;
let nextSessionId = 1;

export function registerCanvasContactHandoff(
  ownerAccountId: string,
  handle: CanvasContactHandler,
): () => void {
  const sessionId = nextSessionId++;
  active = { ownerAccountId, sessionId, handle };
  return () => {
    if (active?.sessionId === sessionId) active = null;
  };
}

export function dispatchCanvasContactIntent(
  ownerAccountId: string,
  intent: MessagesContactIntent,
): boolean {
  return (
    active?.ownerAccountId === ownerAccountId &&
    active.handle(intent)
  );
}

export function executeMessagesContactIntent(
  ownerAccountId: string,
  peerAccountId: string,
  navigate: NavigateFunction,
): "canvas" | "classic" {
  if (
    dispatchCanvasContactIntent(ownerAccountId, {
      kind: "open-message",
      accountId: peerAccountId,
    })
  ) {
    return "canvas";
  }
  void navigate(buildConversationRoute(peerAccountId), {
    state: productLocationState(ownerAccountId),
  });
  return "classic";
}
import type { NavigateFunction } from "react-router";

import {
  buildConversationRoute,
  productLocationState,
} from "../router/routeDescriptors";
