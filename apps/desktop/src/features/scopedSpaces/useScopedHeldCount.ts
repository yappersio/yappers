// How many messages the word filter holds in a Space (0.0.1 test #51), for the members who may
// approve them: the Space menu's entry and the notice above the channel list say it. The count is
// read through the bridge when the Space comes on screen and again whenever the Space says it
// changed (a new held message, an approval, a deletion); a message whose time ran out is not counted.

import { useEffect, useState } from "react";

import { scopedHeldMessages } from "../../bridge/scopedWordFilterBridge";

import { useSpaceInvalidation } from "./useSpaceInvalidation";

/** `enabled` is false for a reader who may not approve held messages: nothing is read for them. */
export function useScopedHeldCount(spaceId: string, enabled: boolean): number {
  const [count, setCount] = useState(0);
  const [version, setVersion] = useState(0);

  useSpaceInvalidation(spaceId, () => setVersion((value) => value + 1));
  useEffect(() => {
    if (!enabled) {
      setCount(0);
      return undefined;
    }
    let current = true;
    scopedHeldMessages(spaceId).then(
      (held) => {
        const now = Date.now();
        if (current) setCount(held.filter(({ message }) => (message.review?.expiresAtMs ?? 0) > now).length);
      },
      // A count that cannot be read says nothing; the queue itself shows the failure.
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [enabled, spaceId, version]);

  return enabled ? count : 0;
}
