// What the message rows, the sidebar and the channel header may ask of the scene about threads
// (docs/design/threads.md). The Space scene provides it for the channel on screen; a surface with
// no threads (a direct conversation, a group chat, the Canvas) has none, so its rows draw no
// thread control at all.

import { createContext, useContext } from "react";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import type { MessageCatalog } from "../../../i18n/types";

import { threadAgo } from "./threadModel";

export interface ThreadActions {
  /** The reader holds `create_threads` in the channel on screen: "Create thread" shows. */
  canCreate: boolean;
  /**
   * Opens a thread (its panel; full screen on a phone), going to its channel first if needed.
   * `created`: the reader started it just now, so the lists may not hold it yet.
   */
  openThread(target: { channelId: string; anchor: string; summary?: ScopedThreadSummary; created?: boolean }): void;
  /** Asks for a title, makes a thread on `message` and opens it. */
  createThread(message: ScopedMessage): void;
  /** Opens a channel's Threads list. */
  openThreadList(channelId: string): void;
}

const ThreadActionsContext = createContext<ThreadActions | null>(null);

export const ThreadActionsProvider = ThreadActionsContext.Provider;

/** The scene's thread actions, or null where threads are not offered. */
export function useThreadActions(): ThreadActions | null {
  return useContext(ThreadActionsContext);
}

export type ThreadsText = MessageCatalog["threads"];

/** "just now", "2m", "3h", "4d": how long before `nowMs` something happened. */
export function agoLabel(text: ThreadsText, thenMs: number, nowMs: number = Date.now()): string {
  const ago = threadAgo(thenMs, nowMs);
  return ago.kind === "now" ? text.threadAgoNow : text.threadAgo(ago.count, ago.unit);
}
