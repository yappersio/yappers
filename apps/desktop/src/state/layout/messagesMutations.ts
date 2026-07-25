import { isLocalLayoutId, UI_LAYOUT_MAX_CANVASES } from "./limits";
import {
  isValidCanvasName,
  parseMessagesLayout,
  type CanvasRecord,
  type MessagesDestination,
} from "./messagesSchema";
import { isBoundedStableId, type UiLayoutDocument } from "./schema";

export type CanvasMoveDirection = "backward" | "forward";

export function createMessagesCanvas(
  document: UiLayoutDocument,
  canvasId: string,
  name: string,
): UiLayoutDocument {
  const trimmedName = name.trim();
  if (
    !isLocalLayoutId(canvasId) ||
    !isValidCanvasName(trimmedName) ||
    document.messages.canvases[canvasId] !== undefined ||
    document.messages.canvasOrder.length >= UI_LAYOUT_MAX_CANVASES
  ) {
    return document;
  }
  const canvas: CanvasRecord = {
    name: trimmedName,
    focusedPanelId: null,
    appearance: structuredClone(document.messages.defaults.appearance),
    root: null,
    panels: {},
  };
  return commitMessages(document, {
    ...document.messages,
    canvasOrder: [...document.messages.canvasOrder, canvasId],
    canvases: {
      ...document.messages.canvases,
      [canvasId]: canvas,
    },
  });
}

export function renameMessagesCanvas(
  document: UiLayoutDocument,
  canvasId: string,
  name: string,
): UiLayoutDocument {
  const canvas = document.messages.canvases[canvasId];
  const trimmedName = name.trim();
  if (
    canvas === undefined ||
    !isValidCanvasName(trimmedName) ||
    canvas.name === trimmedName
  ) {
    return document;
  }
  return commitMessages(document, {
    ...document.messages,
    canvases: {
      ...document.messages.canvases,
      [canvasId]: { ...canvas, name: trimmedName },
    },
  });
}

export function commitMessagesCanvas(
  document: UiLayoutDocument,
  canvasId: string,
  canvas: CanvasRecord,
): UiLayoutDocument {
  if (document.messages.canvases[canvasId] === undefined) return document;
  const messages = {
    ...document.messages,
    canvases: { ...document.messages.canvases, [canvasId]: canvas },
  };
  const parsed = parseMessagesLayout(messages, isBoundedStableId);
  return parsed === null ? document : commitMessages(document, parsed);
}

export function moveMessagesCanvas(
  document: UiLayoutDocument,
  canvasId: string,
  direction: CanvasMoveDirection,
): UiLayoutDocument {
  const index = document.messages.canvasOrder.indexOf(canvasId);
  const target = direction === "backward" ? index - 1 : index + 1;
  if (index < 0 || target < 0 || target >= document.messages.canvasOrder.length) {
    return document;
  }
  const canvasOrder = [...document.messages.canvasOrder];
  [canvasOrder[index], canvasOrder[target]] = [
    canvasOrder[target],
    canvasOrder[index],
  ];
  return commitMessages(document, { ...document.messages, canvasOrder });
}

export function deleteMessagesCanvas(
  document: UiLayoutDocument,
  canvasId: string,
): UiLayoutDocument {
  if (document.messages.canvases[canvasId] === undefined) return document;
  const canvases = { ...document.messages.canvases };
  delete canvases[canvasId];
  const canvasOrder = document.messages.canvasOrder.filter(
    (candidate) => candidate !== canvasId,
  );
  const lastDestination =
    document.messages.lastDestination.type === "canvas" &&
    document.messages.lastDestination.canvasId === canvasId
      ? destinationAfterCanvasDelete(document, canvasId)
      : document.messages.lastDestination;
  return commitMessages(document, {
    ...document.messages,
    canvasOrder,
    canvases,
    lastDestination,
  });
}

export function destinationAfterCanvasDelete(
  document: UiLayoutDocument,
  canvasId: string,
): MessagesDestination {
  const index = document.messages.canvasOrder.indexOf(canvasId);
  if (index < 0) return { type: "classic" };
  const next =
    document.messages.canvasOrder[index + 1] ??
    document.messages.canvasOrder[index - 1];
  return next === undefined
    ? { type: "classic" }
    : { type: "canvas", canvasId: next };
}

export function selectMessagesDestination(
  document: UiLayoutDocument,
  destination: MessagesDestination,
): UiLayoutDocument {
  if (
    destination.type === "canvas" &&
    document.messages.canvases[destination.canvasId] === undefined
  ) {
    return document;
  }
  if (sameDestination(document.messages.lastDestination, destination)) {
    return document;
  }
  return commitMessages(document, {
    ...document.messages,
    lastDestination: destination,
  });
}

export function rememberClassicAccount(
  document: UiLayoutDocument,
  accountId: string | null,
): UiLayoutDocument {
  if (
    (accountId !== null && !isStableAccountId(accountId)) ||
    document.messages.classic.lastAccountId === accountId
  ) {
    return document;
  }
  return commitMessages(document, {
    ...document.messages,
    classic: { ...document.messages.classic, lastAccountId: accountId },
  });
}

function sameDestination(
  left: MessagesDestination,
  right: MessagesDestination,
): boolean {
  return (
    left.type === right.type &&
    (left.type === "classic" ||
      (right.type === "canvas" && left.canvasId === right.canvasId))
  );
}

function isStableAccountId(value: string): boolean {
  return (
    value.length > 0 &&
    new TextEncoder().encode(value).byteLength <= 256 &&
    !/[\u0000-\u001f\u007f/\\]/u.test(value)
  );
}

function commitMessages(
  document: UiLayoutDocument,
  messages: UiLayoutDocument["messages"],
): UiLayoutDocument {
  if (document.layoutRevision >= Number.MAX_SAFE_INTEGER) return document;
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    messages,
  };
}
