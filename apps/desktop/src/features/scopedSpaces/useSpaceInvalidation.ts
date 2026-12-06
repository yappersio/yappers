// Calls `onChange` when the backend says something about the Space changed (test round 1, T34b):
// its own scope, matching channels (all if none is named), or a full refresh. The editor and its
// review queue read their own data through the bridge rather than the query store, so they hear the
// same `app-state-changed` events the store's owner does (`useScopedSpacesInvalidationOwner.ts`) and
// read again. Bursts are the caller's to coalesce; the listener is removed with the component.

import { useEffect, useRef } from "react";

import { fullFromElsewhere, listenForInvalidations } from "../../bridge/stateEvents";

export interface SpaceInvalidationOptions {
  /** Only the Space's own scope counts; its channels and threads do not. */
  spaceOnly?: boolean;
  /** The thread anchor whose thread scope counts; channel scopes do not. */
  thread?: string;
  /** Any thread of the Space counts; channel scopes do not. */
  threadsOnly?: boolean;
}

export function useSpaceInvalidation(
  spaceId: string, onChange: () => void, channelId?: string,
  options: SpaceInvalidationOptions = {},
): void {
  const latest = useRef(onChange);
  latest.current = onChange;
  const { spaceOnly = false, thread, threadsOnly = false } = options;
  useEffect(() => {
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      const touches = event.scopes.some((scope) => {
        if (scope.kind === "space") return scope.spaceId === spaceId;
        if (spaceOnly) return false;
        if (scope.kind === "spaceThread") {
          return scope.spaceId === spaceId &&
            (channelId === undefined || scope.channelId === channelId) &&
            (thread === undefined || scope.thread === thread);
        }
        // A thread's messages change with their channel (a reaction, an edit or a delete there
        // publishes the channel's scope only); the sidebar's thread rows do not follow it.
        if (threadsOnly) return false;
        return scope.kind === "spaceChannel" && scope.spaceId === spaceId &&
          (channelId === undefined || scope.channelId === channelId);
      });
      if (fullFromElsewhere(event) || touches) latest.current();
    }).then(
      (stop) => {
        if (stopped) stop();
        else unlisten = stop;
      },
      () => undefined,
    );
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [spaceId, channelId, spaceOnly, thread, threadsOnly]);
}
