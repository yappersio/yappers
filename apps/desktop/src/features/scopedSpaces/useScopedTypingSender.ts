// A Space channel composer's typing signals (test round 1, T29d): one
// `createTypingSender` per channel, ended when the composer leaves the
// channel or stops being one the user writes in (read-only, or editing a
// message), and told when a message the user sent has settled. The sender's
// rules are in `scopedTyping.ts`.

import { useEffect, useMemo } from "react";
import type { StoreApi } from "zustand/vanilla";

import { scopedSetTyping } from "../../bridge/scopedPresenceBridge";
import type { SendQueueState } from "../../state/sendQueue";

import { scopedSendKey, scopedSendQueue, type ScopedSendTarget } from "./scopedSendQueue";
import { threadScopeId } from "./threads/threadModel";
import { createTypingSender, type TypingSender } from "./scopedTyping";

/**
 * Calls `onSettled` each time a row of the channel's send queue leaves it, and returns the stop
 * function. A row leaves once the page holds its message, which is after the backend confirmed
 * the send (or after the user discarded a failed one).
 */
export function subscribeSendSettled(
  queue: StoreApi<SendQueueState<ScopedSendTarget>>,
  key: string,
  onSettled: () => void,
): () => void {
  let rows = queue.getState().rows[key]?.length ?? 0;
  return queue.subscribe((state) => {
    const next = state.rows[key]?.length ?? 0;
    if (next < rows) onSettled();
    rows = next;
  });
}

/**
 * The typing signals of the composer of one channel. `enabled` is false where the user cannot
 * write a new message (a read-only channel, an edit): nothing is signalled there, and a signal
 * running when it turns false ends.
 */
export function useScopedTypingSender(
  spaceId: string,
  channelId: string,
  enabled: boolean,
  thread?: string,
): TypingSender {
  const sender = useMemo(
    () =>
      createTypingSender({
        send: (typing) => scopedSetTyping(spaceId, channelId, typing, thread),
        now: () => performance.now(),
      }),
    [channelId, spaceId, thread],
  );

  // Leaving the channel, or the composer, ends the signal.
  useEffect(() => () => sender.stop(), [sender]);
  useEffect(() => sender.setEnabled(enabled), [enabled, sender]);

  // The backend ends this device's typing when a send lands. A user who already typed the next
  // message signals again on the next input once that send has settled.
  useEffect(
    () =>
      subscribeSendSettled(
        scopedSendQueue.store,
        scopedSendKey(spaceId, thread === undefined ? channelId : threadScopeId(channelId, thread)),
        sender.rearm,
      ),
    [channelId, sender, spaceId, thread],
  );

  return sender;
}
