// Who types in the direct-message conversations on screen. One `dm-typing-changed` listener
// serves every view of the Messages screens; it stands while any view watches and goes with the
// last one. The backend has no read of who types now, so a change that lands while nobody
// listens is not known later: the state is dropped with the listener, and the next event for a
// friend starts it again. The rules of the events are in `dmTyping.ts`.

import { useEffect, useSyncExternalStore } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import { listenForDmTyping, type DmTypingChanged } from "../../bridge/dmTypingBridge";

import { isDmPeerTyping, NO_DM_TYPING, reduceDmTyping, type DmTypingState } from "./dmTyping";

let state: DmTypingState = NO_DM_TYPING;
let views = 0;
let listening: Promise<UnlistenFn> | null = null;
const subscribers = new Set<() => void>();

function notify(): void {
  for (const subscriber of subscribers) subscriber();
}

function onChanged(event: DmTypingChanged): void {
  const next = reduceDmTyping(state, event);
  if (next === state) return;
  state = next;
  notify();
}

/** Starts watching; the returned function stops it. */
export function watchDmTyping(): () => void {
  views += 1;
  if (listening === null) {
    const started = listenForDmTyping(onChanged);
    listening = started;
    // Without the event channel (a test) nobody types; the next watch asks it to listen again.
    started.catch(() => {
      if (listening === started) listening = null;
    });
  }
  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    views -= 1;
    if (views > 0) return;
    const stopping = listening;
    listening = null;
    state = NO_DM_TYPING;
    notify();
    if (stopping !== null) void stopping.then((stop) => stop(), () => undefined);
  };
}

function subscribe(subscriber: () => void): () => void {
  subscribers.add(subscriber);
  return () => subscribers.delete(subscriber);
}

/**
 * Whether the friend `peerAccountId` appears to type to `accountId` while the calling view is
 * mounted, as the backend reports it; false until its first event.
 */
export function useDmPeerTyping(accountId: string, peerAccountId: string): boolean {
  useEffect(() => watchDmTyping(), []);
  return useSyncExternalStore(
    subscribe,
    () => isDmPeerTyping(state, accountId, peerAccountId),
    () => false,
  );
}
