import { useCallback, useLayoutEffect, useState } from "react";
import type { SendQueue } from "../../state/sendQueue";
import type { NewestAction } from "../../shared/ui/composite/timeline/TimelinePosition";

/** Follow the writer's action even if a pending row replaced another or the history was re-keyed. */
export function useSendFollow<Target>(queue: SendQueue<Target>, key: string) {
  const [followRequest, setFollowRequest] = useState<NewestAction>();
  const showNewest = useCallback(() => setFollowRequest({ kind: "jump" }), []);
  useLayoutEffect(() => queue.onLocalSend(key, () => setFollowRequest({ kind: "send" })), [queue, key]);
  return { followRequest, showNewest };
}
