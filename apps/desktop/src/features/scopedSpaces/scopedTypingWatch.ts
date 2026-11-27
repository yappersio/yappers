// Who types in the channels on screen (test round 1, T29d; plan slice S45c).
// A channel's typers are read when its first view watches it and replaced by
// each `scoped-typing-changed` event for it; every view of the same channel
// shares one copy, and the last view to stop watching drops it. One event
// listener serves every watched channel and goes when none is watched, so a
// list is only ever kept while its events are heard. The listener stands
// before a channel's read is asked, so no change falls between the two: an
// event that lands while a read is out wins over the read, which is dropped
// (an event carries the channel's whole list, and every change sends one). The
// UI never ends a typer itself: the backend ends one eight seconds after its
// last signal and sends that change. A failed read leaves the channel with no
// typers until its next event.

import { useEffect, useSyncExternalStore } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import {
  listenForScopedTyping,
  scopedChannelTypers,
  type ScopedTypingChanged,
} from "../../bridge/scopedPresenceBridge";

interface Watch {
  spaceId: string;
  channelId: string;
  /** The thread's anchor; absent for the channel itself, which ignores a thread's events. */
  thread: string | undefined;
  views: number;
  /** The typers as the last event or read gave them; `null` before either. */
  accountIds: readonly string[] | null;
  /** Bumped by every event and read, so a read an event overtook is dropped. */
  generation: number;
}

const NO_TYPERS: readonly string[] = [];

const watches = new Map<string, Watch>();
const subscribers = new Set<() => void>();
let listening: Promise<UnlistenFn> | null = null;

function watchKey(spaceId: string, channelId: string, thread?: string): string {
  return thread === undefined ? `${spaceId}\n${channelId}` : `${spaceId}\n${channelId}\n${thread}`;
}

function notify(): void {
  for (const subscriber of subscribers) subscriber();
}

function isWatched(watch: Watch): boolean {
  return watches.get(watchKey(watch.spaceId, watch.channelId, watch.thread)) === watch;
}

function read(watch: Watch): void {
  if (!isWatched(watch)) return;
  const generation = ++watch.generation;
  void (watch.thread === undefined
    ? scopedChannelTypers(watch.spaceId, watch.channelId)
    : scopedChannelTypers(watch.spaceId, watch.channelId, watch.thread)
  ).then(
    (typers) => {
      if (!isWatched(watch) || watch.generation !== generation) return;
      watch.accountIds = typers.accountIds;
      notify();
    },
    () => undefined,
  );
}

function onChanged(event: ScopedTypingChanged): void {
  const watch = watches.get(watchKey(event.spaceId, event.channelId, event.thread));
  if (watch === undefined) return;
  watch.generation += 1;
  watch.accountIds = event.accountIds;
  notify();
}

/** The one listener, started with the first watch. */
function listen(): Promise<UnlistenFn> {
  if (listening === null) {
    const started = listenForScopedTyping(onChanged);
    listening = started;
    // Without the event channel (a test) the channel is still read once; the next watch asks the
    // channel to listen again.
    started.catch(() => {
      if (listening === started) listening = null;
    });
  }
  return listening;
}

/** Starts watching one channel's typers; the returned function stops it. */
export function watchScopedTyping(spaceId: string, channelId: string, thread?: string): () => void {
  const key = watchKey(spaceId, channelId, thread);
  let watch = watches.get(key);
  if (watch === undefined) {
    const fresh: Watch = { spaceId, channelId, thread, views: 0, accountIds: null, generation: 0 };
    watches.set(key, fresh);
    watch = fresh;
    const ask = () => read(fresh);
    void listen().then(ask, ask);
  }
  watch.views += 1;
  const held = watch;
  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    held.views -= 1;
    if (held.views > 0) return;
    if (isWatched(held)) watches.delete(key);
    notify();
    if (watches.size === 0 && listening !== null) {
      const stopping = listening;
      listening = null;
      void stopping.then((stop) => stop(), () => undefined);
    }
  };
}

function subscribe(subscriber: () => void): () => void {
  subscribers.add(subscriber);
  return () => subscribers.delete(subscriber);
}

/**
 * A watched channel's typers as the last event or read gave them, the most recent first; `null`
 * before either, and for a channel nobody watches.
 */
export function currentScopedTypers(
  spaceId: string,
  channelId: string,
  thread?: string,
): readonly string[] | null {
  return watches.get(watchKey(spaceId, channelId, thread))?.accountIds ?? null;
}

/**
 * The accounts typing in one channel while the calling view is mounted, the most recent first,
 * as the backend reports them (this account and the blocked ones are left out by `shownTypers`);
 * none until the first answer.
 */
export function useScopedChannelTypers(
  spaceId: string,
  channelId: string,
  thread?: string,
): readonly string[] {
  useEffect(() => watchScopedTyping(spaceId, channelId, thread), [channelId, spaceId, thread]);
  const accountIds = useSyncExternalStore(
    subscribe,
    () => currentScopedTypers(spaceId, channelId, thread),
    () => null,
  );
  return accountIds ?? NO_TYPERS;
}
