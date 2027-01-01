// Reads of the thread surfaces (docs/design/threads.md): a channel's thread list, the sidebar's
// thread rows, a forum's tags and a thread's message pages. Each is read through the bridge and
// read again when the backend says the Space changed (`useSpaceInvalidation`), so a thread's list
// and panel follow a message, a rename or an archive without the query store. Bursts of changes
// share one read in flight and, where asked, a minimum gap; every timer and listener is removed
// with the component.

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import {
  scopedChannelThreads,
  scopedForumTags,
  scopedSidebarThreads,
  scopedThreadMessages,
  type ScopedForumTags,
} from "../../../bridge/scopedThreadsBridge";
import type { ScopedSidebarThreads, ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { toggleScopedReaction } from "../scopedReactionModel";
import { useSpaceInvalidation } from "../useSpaceInvalidation";
import { listenThreadReactions, type ThreadReactionPatch } from "./threadReactionPatches";
import { createThreadWindow } from "./threadWindow";

export type ReadState<T> =
  | { status: "loading" }
  | { status: "ready"; data: T }
  /** A read failed; `data` is what an earlier read held, if any. */
  | { status: "error"; errorCode: string; data: T | null };

export interface InvalidatedRead<T> {
  state: ReadState<T>;
  /** Reads again now (a Retry, or after the reader's own change). */
  reload(): void;
}

/**
 * Reads `load` now, and again on each change of `readKey` and each invalidation of the Space (of
 * `channelId` when given). An answer for an older key or after unmount is dropped. `minGapMs`
 * keeps invalidation-driven reads at least that far apart (a trailing read follows), for the
 * surfaces that change with every message of the Space.
 */
export function useInvalidatedRead<T>(
  spaceId: string,
  channelId: string | undefined,
  readKey: string,
  load: () => Promise<T>,
  {
    enabled = true,
    minGapMs = 0,
    thread,
    threadsOnly = false,
  }: { enabled?: boolean; minGapMs?: number; thread?: string; threadsOnly?: boolean } = {},
): InvalidatedRead<T> {
  const [state, setState] = useState<ReadState<T>>({ status: "loading" });
  const loadRef = useRef(load);
  loadRef.current = load;
  const generation = useRef(0);
  const running = useRef(false);
  const again = useRef(false);
  const lastStart = useRef(0);
  const timer = useRef<number | null>(null);
  const live = useRef(true);
  const held = useRef<T | null>(null);

  const read = useCallback(() => {
    if (!enabled) return;
    if (running.current) {
      again.current = true;
      return;
    }
    running.current = true;
    lastStart.current = Date.now();
    const mine = generation.current;
    void (async () => {
      do {
        again.current = false;
        try {
          const data = await loadRef.current();
          if (!live.current || mine !== generation.current) break;
          held.current = data;
          setState({ status: "ready", data });
        } catch (error) {
          if (!live.current || mine !== generation.current) break;
          setState({ status: "error", errorCode: commandErrorCode(error), data: held.current });
        }
      } while (again.current && live.current && mine === generation.current);
      if (mine === generation.current) running.current = false;
    })();
  }, [enabled]);

  const requested = useCallback(() => {
    if (minGapMs === 0) {
      read();
      return;
    }
    if (timer.current !== null) return;
    const wait = Math.max(0, lastStart.current + minGapMs - Date.now());
    if (wait === 0) {
      read();
      return;
    }
    timer.current = window.setTimeout(() => {
      timer.current = null;
      read();
    }, wait);
  }, [minGapMs, read]);

  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
      if (timer.current !== null) window.clearTimeout(timer.current);
      timer.current = null;
    };
  }, []);

  // A new key starts a fresh read; what an older key held is not shown.
  useEffect(() => {
    generation.current += 1;
    running.current = false;
    again.current = false;
    held.current = null;
    setState({ status: "loading" });
    read();
  }, [read, readKey]);

  useSpaceInvalidation(spaceId, requested, channelId, { thread, threadsOnly });
  const reload = useCallback(() => read(), [read]);
  return { state, reload };
}

/** A channel's threads, latest activity first, archived ones included (the backend's order). */
export function useChannelThreads(
  spaceId: string,
  channelId: string,
  enabled = true,
): InvalidatedRead<ScopedThreadSummary[]> {
  return useInvalidatedRead(spaceId, channelId, `${spaceId}:${channelId}`, () =>
    scopedChannelThreads(spaceId, channelId), { enabled });
}

/** The sidebar's thread rows of a Space: one read per second at most while messages arrive. */
export function useSidebarThreads(
  spaceId: string,
  enabled = true,
): InvalidatedRead<ScopedSidebarThreads[]> {
  return useInvalidatedRead(spaceId, undefined, spaceId, () => scopedSidebarThreads(spaceId), {
    enabled,
    minGapMs: 1_000,
    threadsOnly: true,
  });
}

/** A forum's tags and whether a post must carry one. */
export function useForumTags(
  spaceId: string,
  channelId: string,
  enabled = true,
): InvalidatedRead<ScopedForumTags> {
  return useInvalidatedRead(spaceId, channelId, `${spaceId}:${channelId}`, () =>
    scopedForumTags(spaceId, channelId), { enabled });
}

/** `messages` with the reader's unconfirmed reaction toggles laid over them, in order. */
export function applyReactionToggles(
  messages: readonly ScopedMessage[],
  toggles: readonly ThreadReactionPatch[],
): readonly ScopedMessage[] {
  if (toggles.length === 0) return messages;
  return messages.map((message) => {
    const mine = toggles.filter((toggle) => toggle.messageId === message.messageId);
    if (mine.length === 0) return message;
    return {
      ...message,
      reactions: mine.reduce((chips, toggle) => toggleScopedReaction(chips, toggle.emoji, toggle.present), message.reactions),
    };
  });
}

type PageStatus = "idle" | "loading" | "error";

export interface ThreadMessagesView {
  status: "loading" | "ready" | "error";
  errorCode: string | null;
  /** Newest first, as a channel page is. */
  messages: readonly ScopedMessage[];
  hasOlder: boolean;
  olderStatus: PageStatus;
  loadOlder(): Promise<boolean>;
  /** The messages stop short of the newest one (the reader paged far up). */
  hasNewer: boolean;
  newerStatus: PageStatus;
  loadNewer(): Promise<boolean>;
  showNewest(): Promise<boolean>;
  /** The timeline's top row, or null while it follows the newest message. */
  noteReader(messageId: string | null): void;
  /** Rows that stay held while they are shown (the message being edited). */
  keepRows(messageIds: readonly string[]): void;
  reload(): void;
}

/** Each page a refresh takes keeps the next one at least this far away. */
const THREAD_PAGE_GAP_MS = 250;

/**
 * A thread's messages: a bounded window (`threadWindow.ts`) read again on every change of the
 * Space's channel, with the older and newer pages the reader pages in.
 */
export function useThreadMessages(
  spaceId: string,
  channelId: string,
  anchor: string,
): ThreadMessagesView {
  const readKey = `${spaceId}:${channelId}:${anchor}`;
  const held = useMemo(
    () => createThreadWindow((before, limit) => scopedThreadMessages(spaceId, channelId, anchor, before, limit)),
    [anchor, channelId, spaceId],
  );
  const { window, older, newer } = useSyncExternalStore(held.subscribe, held.getState, held.getState);
  const pages = useRef(1);
  const { state, reload } = useInvalidatedRead(spaceId, channelId, readKey, async () => {
    pages.current = await held.refresh();
    return { pages: pages.current };
  }, { minGapMs: THREAD_PAGE_GAP_MS * pages.current, thread: anchor });
  const landed = state.status === "loading" ? null : state.data;

  // Reactions the reader toggled here that the next read has not confirmed: laid over the messages
  // at once, dropped when a read lands (it holds what the backend has, or the rolled-back toggle).
  const [toggles, setToggles] = useState<readonly ThreadReactionPatch[]>([]);
  useEffect(
    () =>
      listenThreadReactions((patch) => {
        if (patch.spaceId === spaceId && patch.channelId === channelId) setToggles((waiting) => [...waiting, patch]);
      }),
    [channelId, spaceId],
  );
  useEffect(() => {
    setToggles([]);
  }, [landed, readKey]);

  const messages = useMemo(() => applyReactionToggles(window.messages, toggles), [toggles, window.messages]);

  return {
    status: state.status === "loading" ? "loading" : state.status === "error" && landed === null ? "error" : "ready",
    errorCode: state.status === "error" ? state.errorCode : null,
    messages,
    hasOlder: window.nextCursor !== null,
    olderStatus: older,
    loadOlder: held.loadOlder,
    hasNewer: window.hasNewer,
    newerStatus: newer,
    loadNewer: held.loadNewer,
    showNewest: held.showNewest,
    noteReader: held.noteReader,
    keepRows: held.keepRows,
    reload,
  };
}
