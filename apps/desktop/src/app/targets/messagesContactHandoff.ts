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

type CanvasContactHandler = (intent: MessagesContactIntent) => void;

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
      dragPointerId: number | null;
      lastDragPoint: ContactDragPoint | null;
    }
  | null = null;
let nextSessionId = 1;

export function registerCanvasContactHandoff(
  ownerAccountId: string,
  handle: CanvasContactHandler,
  drag: CanvasContactDragHandler | null = null,
): () => void {
  const sessionId = nextSessionId++;
  clearActiveDrag(active);
  active = {
    ownerAccountId,
    sessionId,
    handle,
    drag,
    dragPointerId: null,
    lastDragPoint: null,
  };
  return () => {
    if (active?.sessionId !== sessionId) return;
    clearActiveDrag(active);
    active = null;
  };
}

export function startCanvasContactDrag(
  ownerAccountId: string,
  intent: MessagesContactIntent,
  point: ContactDragPoint,
): boolean {
  const current = active;
  if (
    current?.ownerAccountId !== ownerAccountId ||
    current.drag === null ||
    current.dragPointerId !== null ||
    current.drag.start(intent, point) !== true
  ) {
    return false;
  }
  current.dragPointerId = point.pointerId;
  current.lastDragPoint = point;
  return true;
}

export function moveCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  const current = active;
  if (!ownsActiveDrag(current, ownerAccountId, point.pointerId)) return;
  current.lastDragPoint = point;
  current.drag?.move(point);
}

export function endCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  const current = active;
  if (!ownsActiveDrag(current, ownerAccountId, point.pointerId)) return;
  current.lastDragPoint = point;
  try {
    current.drag?.end(point);
  } finally {
    clearActiveDragOwnership(current);
  }
}

export function cancelCanvasContactDrag(
  ownerAccountId: string,
  point: ContactDragPoint,
): void {
  const current = active;
  if (!ownsActiveDrag(current, ownerAccountId, point.pointerId)) return;
  current.lastDragPoint = point;
  try {
    current.drag?.cancel(point);
  } finally {
    clearActiveDragOwnership(current);
  }
}

function ownsActiveDrag(
  current: typeof active,
  ownerAccountId: string,
  pointerId: number,
): current is NonNullable<typeof active> {
  return (
    current?.ownerAccountId === ownerAccountId &&
    current.drag !== null &&
    current.dragPointerId === pointerId
  );
}

function clearActiveDrag(current: typeof active): void {
  if (
    current === null ||
    current.dragPointerId === null ||
    current.lastDragPoint === null
  ) {
    return;
  }
  try {
    current.drag?.cancel(current.lastDragPoint);
  } finally {
    clearActiveDragOwnership(current);
  }
}

function clearActiveDragOwnership(current: NonNullable<typeof active>): void {
  current.dragPointerId = null;
  current.lastDragPoint = null;
}

export function dispatchCanvasContactIntent(
  ownerAccountId: string,
  intent: MessagesContactIntent,
): boolean {
  const current = active;
  if (current?.ownerAccountId !== ownerAccountId) return false;
  current.handle(intent);
  return true;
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
