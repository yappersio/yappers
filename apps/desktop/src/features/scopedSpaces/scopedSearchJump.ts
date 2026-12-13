// Jumping from a search result to its message (design-system 10.2.1): if
// the message is loaded, the timeline scrolls to it and highlights it; if
// not, replies and shared content can read around the exact operation.
// For targets known only by message ID, older pages load through the existing `loadOlderScopedChannelMessages`
// one by one until it is, at most `JUMP_PAGE_BUDGET` pages per attempt. A
// message still further back reports `notLoaded`, and the result row offers
// "Keep loading" (another attempt of the same budget). The loop checks,
// before every page, that the jump is still the current one for the same
// channel, so a superseded attempt never loads pages or reports. A search
// result and a pinned message name their message by its `messageId`; a
// shared-content entry (test round 1, T23) by the operation that created it.

import { loadOlderScopedChannelMessages, showScopedChannelOperation } from "./scopedChannelMessagesQuery";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Older pages one attempt may load. */
export const JUMP_PAGE_BUDGET = 10;

export type ScopedJumpOutcome =
  /** Loaded: the owner highlights it. */
  | "loaded"
  /** Still not loaded after the budget, with older pages left: offer "Keep loading". */
  | "notLoaded"
  /** Every page is loaded and the message is not among them (it was deleted from history). */
  | "missing"
  /** A page failed to load. */
  | "failed"
  /** A newer jump superseded this one. */
  | "stale";

/** The message to jump to: by its `messageId`, or by the operation that created it. */
export type ScopedJumpTarget = { messageId: string } | { createOperationId: string };

export interface ScopedJumpRequest {
  store: ScopedSpaceQueryStore;
  spaceId: string;
  channelId: string;
  target: ScopedJumpTarget;
  /** True while this attempt is still the current one. */
  isCurrent(): boolean;
  /** Loads the next older page (the existing query, injectable for tests). */
  loadOlder?(store: ScopedSpaceQueryStore, spaceId: string, channelId: string): Promise<void>;
  budget?: number;
}

type Step = { kind: "around"; operation: string } | { kind: "done"; outcome: ScopedJumpOutcome } | { kind: "load" } | { kind: "wait" };

function isJumpTarget(message: { messageId: string; createOperationId: string }, target: ScopedJumpTarget): boolean {
  return "messageId" in target
    ? message.messageId === target.messageId
    : message.createOperationId === target.createOperationId;
}

/** What the store's entry says about the jump now (pure). */
export function scopedJumpStep(
  entry:
    | {
        kind: string;
        status?: string;
        messages?: readonly { messageId: string; createOperationId: string }[];
        nextCursor?: string | null;
      }
    | undefined,
  target: ScopedJumpTarget,
  pagesLoaded: number,
  budget: number,
): Step {
  if (entry === undefined || entry.kind !== "messages" || entry.messages === undefined) {
    return { kind: "done", outcome: "failed" };
  }
  if (entry.messages.some((message) => isJumpTarget(message, target))) return { kind: "done", outcome: "loaded" };
  if ("createOperationId" in target) return { kind: "around", operation: target.createOperationId };
  // A page already in flight (the timeline's own near-top load): wait for it rather than count it.
  if (entry.status === "loading" || entry.status === "loadingMore") return { kind: "wait" };
  if (entry.nextCursor === null || entry.nextCursor === undefined) return { kind: "done", outcome: "missing" };
  if (pagesLoaded > 0 && entry.status === "error") return { kind: "done", outcome: "failed" };
  if (pagesLoaded >= budget) return { kind: "done", outcome: "notLoaded" };
  return { kind: "load" };
}

/** Runs one jump attempt (up to `budget` older pages). */
export async function jumpToScopedMessage(request: ScopedJumpRequest): Promise<ScopedJumpOutcome> {
  const { store, spaceId, channelId, target, isCurrent } = request;
  const loadOlder = request.loadOlder ?? loadOlderScopedChannelMessages;
  const budget = request.budget ?? JUMP_PAGE_BUDGET;
  const key = scopedChannelMessagesKey(spaceId, channelId);
  let pages = 0;
  for (;;) {
    if (!isCurrent()) return "stale";
    const step = scopedJumpStep(store.getState().entries[key], target, pages, budget);
    if (step.kind === "done") return step.outcome;
    if (step.kind === "around") return showScopedChannelOperation(store, spaceId, channelId, step.operation, isCurrent);
    if (step.kind === "wait") {
      await settled(store, key);
      continue;
    }
    await loadOlder(store, spaceId, channelId);
    pages += 1;
  }
}

/** Resolves once the entry under `key` is no longer loading (a store subscription, never a poll). */
function settled(store: ScopedSpaceQueryStore, key: string): Promise<void> {
  return new Promise((resolve) => {
    const busy = () => {
      const status = store.getState().entries[key]?.status;
      return status === "loading" || status === "loadingMore";
    };
    if (!busy()) {
      resolve();
      return;
    }
    const unsubscribe = store.subscribe(() => {
      if (busy()) return;
      unsubscribe();
      resolve();
    });
  });
}
