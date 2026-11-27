// Calls `onChange` when the backend says something about the Space changed (test round 1, T34b):
// its own scope, matching channels (all if none is named), or a full refresh. The editor and its
// review queue read their own data through the bridge rather than the query store, so they hear the
// same `app-state-changed` events the store's owner does (`useScopedSpacesInvalidationOwner.ts`) and
// read again. Bursts are the caller's to coalesce; the listener is removed with the component.

import { useEffect, useRef } from "react";

import { fullFromElsewhere, listenForInvalidations } from "../../bridge/stateEvents";

export function useSpaceInvalidation(
  spaceId: string, onChange: () => void, channelId?: string,
): void {
  const latest = useRef(onChange);
  latest.current = onChange;
  useEffect(() => {
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      const touches = event.scopes.some(
        (scope) =>
          (scope.kind === "space" && scope.spaceId === spaceId) ||
          ((scope.kind === "spaceChannel" || scope.kind === "spaceThread") && scope.spaceId === spaceId &&
            (channelId === undefined || scope.channelId === channelId)),
      );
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
  }, [spaceId, channelId]);
}
