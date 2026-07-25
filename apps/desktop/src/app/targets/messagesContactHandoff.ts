import type { NavigateFunction } from "react-router";

import {
  buildConversationRoute,
  productLocationState,
} from "../router/routeDescriptors";

export interface MessagesContactIntent {
  kind: "open-message";
  accountId: string;
}

export const MESSAGES_DRAG_THRESHOLD_PX = 6;

type CanvasContactHandler = (intent: MessagesContactIntent) => boolean;

export interface ContactDragPoint {
  pointerId: number;
  x: number;
  y: number;
  timestamp: number;
}

export interface CanvasContactDragHandler {
  start(intent: MessagesContactIntent, point: ContactDragPoint): boolean;
  move(point: ContactDragPoint): void;
  end(point: ContactDragPoint): void;
  cancel(point: ContactDragPoint): void;
}

let active:
  | {
      ownerAccountId: string;
      sessionId: number;
      handle: CanvasContactHandler;
      drag: CanvasContactDragHandler | null;
    }
  | null = null;
let nextSessionId = 1;

export function registerCanvasContactHandoff(
  ownerAccountId: string,
  handle: CanvasContactHandler,
  drag: CanvasContactDragHandler | null = null,
): () => void {
  const sessionId = nextSessionId++;
  active = { ownerAccountId, sessionId, handle, drag };
  return () => {
    if (active?.sessionId === sessionId) active = null;
  };
}

export function startCanvasContactDrag(
  ownerAccountId: string,
  intent: MessagesContactIntent,
  point: ContactDragPoint,
): boolean {
  return (
    active?.ownerAccountId === ownerAccountId &&
    active.drag?.start(intent, point) === true
  );
}

export function moveCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  if (active?.ownerAccountId === ownerAccountId) active.drag?.move(point);
}

export function endCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  if (active?.ownerAccountId === ownerAccountId) active.drag?.end(point);
}

export function cancelCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  if (active?.ownerAccountId === ownerAccountId) active.drag?.cancel(point);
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
