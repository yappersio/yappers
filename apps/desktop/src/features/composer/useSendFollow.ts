import { useCallback, useLayoutEffect, useState } from "react";
import type { SendQueue } from "../../state/sendQueue";

/** Follow the writer's action even if a pending row replaced another or the history was re-keyed. */
export function useSendFollow<Target>(queue: SendQueue<Target>, key: string, loadNewest?: () => void) {
  const [followToken, setFollowToken] = useState(0);
  const showNewest = useCallback(() => {
    setFollowToken((token) => token + 1);
    loadNewest?.();
  }, [loadNewest]);
  useLayoutEffect(() => queue.onLocalSend(key, showNewest), [queue, key, showNewest]);
  return { followToken, showNewest };
}
