// Calls `onChange` when the backend says something about the Space changed (test round 1, T34b):
// its own scope, any of its channels' scopes, or a full refresh. The word filter's editor and its
// review queue read their own data through the bridge rather than the query store, so they hear the
// same `app-state-changed` events the store's owner does (`useScopedSpacesInvalidationOwner.ts`) and
// read again. Bursts are the caller's to coalesce; the listener is removed with the component.

import { useEffect, useRef } from "react";

import { listenForInvalidations } from "../../bridge/stateEvents";

export function useSpaceInvalidation(spaceId: string, onChange: () => void): void {
  const latest = useRef(onChange);
  latest.current = onChange;
  useEffect(() => {
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      const touches = event.scopes.some(
        (scope) =>
          (scope.kind === "space" || scope.kind === "spaceChannel") && scope.spaceId === spaceId,
      );
      if (event.full || touches) latest.current();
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
  }, [spaceId]);
}
