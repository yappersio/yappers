import type {
  ConversationAroundResponse,
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";
import { compareDecimalStrings, mergeNewestFirstMessages } from "./messagesModel";

export const CONVERSATION_MAX_LOADED_PAGES = 8;
export const CONVERSATION_MAX_RETAINED_MESSAGES = 800;

export interface ConversationWindow {
  mode: "tail" | "archive";
  pages: readonly (readonly ConversationMessageSnapshot[])[];
  messages: readonly ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
}

export function emptyConversationWindow(): ConversationWindow {
  return {
    mode: "tail",
    pages: [],
    messages: [],
    nextBeforeSeq: null,
  };
}

/** A backend-acknowledged deletion also removes a loaded archive row, without moving the reader. */
export function dropDeletedConversationMessage(
  current: ConversationWindow,
  deliveryId: string,
): ConversationWindow {
  if (!current.messages.some((message) => message.deliveryId === deliveryId)) return current;
  return {
    ...current,
    pages: current.pages.map((page) => page.filter((message) => message.deliveryId !== deliveryId)),
    messages: current.messages.filter((message) => message.deliveryId !== deliveryId),
  };
}

export function replaceConversationWindow(
  page: ConversationPageResponse,
): ConversationWindow {
  return normalizeWindow(
    "tail",
    [deduplicatePage(page.messages)],
    page.nextBeforeSeq,
    "oldest",
  );
}

/**
 * The window of the page around one message (test round 1, T23, "Show in chat"). While newer
 * messages remain it stands apart from the newest end (`archive`: the way back is
 * `returnToNewest`); once the page reaches the newest it is the tail, like any other.
 */
export function aroundConversationWindow(
  page: ConversationAroundResponse,
): ConversationWindow {
  return normalizeWindow(
    page.hasNewer ? "archive" : "tail",
    [deduplicatePage(page.messages)],
    page.nextBeforeSeq,
    "oldest",
  );
}

export function refreshConversationTail(
  current: ConversationWindow,
  page: ConversationPageResponse,
): ConversationWindow {
  if (current.mode === "archive") return current;
  if (current.pages.length === 0) return replaceConversationWindow(page);
  // A complete read is authoritative, including an empty conversation after deletion.
  if (page.nextBeforeSeq === null) return replaceConversationWindow(page);
  const oldest = page.messages.at(-1);
  if (oldest === undefined) return current;
  // The refreshed range replaces old rows. Keep only history before that range; a union would
  // resurrect deleted messages. Creation time, then arrival sequence, is the page's order.
  const outsideRange = current.pages.map((messages) => messages.filter((message) =>
    message.createdAtMs < oldest.createdAtMs ||
    (message.createdAtMs === oldest.createdAtMs &&
      compareDecimalStrings(message.archiveSeq, oldest.archiveSeq) < 0)));
  const [newest, ...older] = outsideRange;
  const mergedNewest = mergeNewestFirstMessages(
    newest ?? [],
    page.messages,
    "newer",
  );
  return normalizeWindow(
    "tail",
    [mergedNewest, ...older],
    current.nextBeforeSeq,
    "oldest",
  );
}

export function appendConversationOlder(
  current: ConversationWindow,
  page: ConversationPageResponse,
): ConversationWindow {
  const knownDeliveryIds = new Set(
    current.messages.map((message) => message.deliveryId),
  );
  const knownArchiveSequences = new Set(
    current.messages.map((message) => message.archiveSeq),
  );
  const older = deduplicatePage(page.messages).filter(
    (message) =>
      !knownDeliveryIds.has(message.deliveryId) &&
      !knownArchiveSequences.has(message.archiveSeq),
  );
  if (older.length === 0) {
    return {
      ...current,
      nextBeforeSeq: page.nextBeforeSeq,
    };
  }
  const pages = [...current.pages, older];
  const overflowedPages =
    pages.length > CONVERSATION_MAX_LOADED_PAGES;
  return normalizeWindow(
    overflowedPages ? "archive" : current.mode,
    overflowedPages
      ? pages.slice(pages.length - CONVERSATION_MAX_LOADED_PAGES)
      : pages,
    page.nextBeforeSeq,
    "newest",
  );
}

function normalizeWindow(
  mode: ConversationWindow["mode"],
  sourcePages: readonly (readonly ConversationMessageSnapshot[])[],
  nextBeforeSeq: string | null,
  trimEdge: "newest" | "oldest",
): ConversationWindow {
  const knownDeliveryIds = new Set<string>();
  const knownArchiveSequences = new Set<string>();
  const pages = sourcePages
    .map((page) =>
      page.filter((message) => {
        if (
          knownDeliveryIds.has(message.deliveryId) ||
          knownArchiveSequences.has(message.archiveSeq)
        ) {
          return false;
        }
        knownDeliveryIds.add(message.deliveryId);
        knownArchiveSequences.add(message.archiveSeq);
        return true;
      }),
    )
    .filter((page) => page.length > 0);
  let count = pages.reduce((total, page) => total + page.length, 0);
  let trimmed = false;
  while (count > CONVERSATION_MAX_RETAINED_MESSAGES) {
    const pageIndex = trimEdge === "newest" ? 0 : pages.length - 1;
    const current = pages[pageIndex];
    if (current === undefined) break;
    const remove = Math.min(
      count - CONVERSATION_MAX_RETAINED_MESSAGES,
      current.length,
    );
    if (remove === current.length) {
      pages.splice(pageIndex, 1);
    } else {
      pages[pageIndex] =
        trimEdge === "newest"
          ? current.slice(remove)
          : current.slice(0, current.length - remove);
    }
    count -= remove;
    trimmed = true;
  }
  const messages = pages.flat();
  const effectiveMode = trimEdge === "newest" && trimmed ? "archive" : mode;
  const effectiveCursor =
    trimEdge === "oldest" && trimmed
      ? messages.at(-1)?.pageCursor ?? null
      : nextBeforeSeq;
  return {
    mode: effectiveMode,
    pages,
    messages,
    nextBeforeSeq: effectiveCursor,
  };
}

function deduplicatePage(
  messages: readonly ConversationMessageSnapshot[],
): ConversationMessageSnapshot[] {
  return mergeNewestFirstMessages([], messages, "replace");
}
