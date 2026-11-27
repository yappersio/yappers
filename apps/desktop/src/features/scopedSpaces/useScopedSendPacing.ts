// The composer's pacing in one channel (P-MODERATION-SCALE sections 4 to 6):
// read from the backend when the composer shows and again when the Space's
// own governance changes, then kept by the composer's own sends
// (`scopedPacingModel.ts`), so a message the rate limit, slow mode or the
// new-member wait would leave without effect is never sent. While a wait runs
// it ticks once a second to count down, and stops when it ends.

import { useCallback, useEffect, useRef, useState } from "react";

import { scopedSendPacing, type ScopedSendPace } from "../../bridge/scopedModerationBridge";
import { fullFromElsewhere, listenForInvalidations } from "../../bridge/stateEvents";

import {
  composerPacingAfterSend,
  composerPacingOf,
  composerWait,
  newcomerLeftMs,
  type ScopedComposerPacing,
} from "./scopedPacingModel";

export interface ScopedSendPacingView {
  /** The wait the next message has now, why, how long is left and when it ends; `null` when it may be sent. */
  wait: { pace: ScopedSendPace; leftMs: number; untilMs: number } | null;
  /** The channel's slow mode in seconds for this reader, 0 when off or exempt. */
  slowModeSeconds: number;
  /** #56: how long the reader's newcomer limits still run; `null` when it is not on them. */
  newcomerLeftMs: number | null;
  /** Notes a message this composer just sent. */
  noteSent(): void;
}

export function useScopedSendPacing(spaceId: string, channelId: string, enabled: boolean): ScopedSendPacingView {
  const [pacing, setPacing] = useState<ScopedComposerPacing | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const generation = useRef(0);

  const read = useCallback(() => {
    const current = generation.current + 1;
    generation.current = current;
    void scopedSendPacing(spaceId, channelId).then(
      (next) => {
        if (generation.current !== current) return;
        setNow(Date.now());
        setPacing(composerPacingOf(next));
      },
      () => undefined,
    );
  }, [channelId, spaceId]);

  useEffect(() => {
    setPacing(null);
    if (!enabled) return;
    read();
    let stopped = false;
    let unlisten: (() => void) | null = null;
    // A slow mode or wait set meanwhile reaches this Space's own scope.
    void listenForInvalidations((event) => {
      if (fullFromElsewhere(event) || event.scopes.some((scope) => scope.kind === "space" && scope.spaceId === spaceId)) {
        read();
      }
    }).then(
      (stop) => {
        if (stopped) stop();
        else unlisten = stop;
      },
      () => undefined,
    );
    return () => {
      stopped = true;
      generation.current += 1;
      unlisten?.();
    };
  }, [enabled, read, spaceId]);

  const pending = pacing === null ? null : composerWait(pacing, now);
  const waitUntil = pending?.untilMs ?? null;
  useEffect(() => {
    if (waitUntil === null) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [waitUntil]);

  // The newcomer line counts down a minute at a time, and goes when the limits end.
  const newcomer = newcomerLeftMs(pacing, now);
  const onProbation = newcomer !== null;
  useEffect(() => {
    if (!onProbation) return;
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, [onProbation]);

  const noteSent = useCallback(() => {
    const at = Date.now();
    setNow(at);
    setPacing((current) => (current === null ? current : composerPacingAfterSend(current, at)));
  }, []);

  return {
    wait: pending === null ? null : { pace: pending.pace, leftMs: pending.untilMs - now, untilMs: pending.untilMs },
    slowModeSeconds: pacing === null || pacing.exempt ? 0 : pacing.slowModeSeconds,
    newcomerLeftMs: newcomer,
    noteSent,
  };
}
