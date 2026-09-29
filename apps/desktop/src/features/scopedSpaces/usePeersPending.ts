// The members panel's "Waiting for peers" note (Relay's Peers panel). Presence
// flaps while a network restarts or a peer's announcement is a moment late, and
// a note that comes and goes with it reads as noise, so the note shows only once
// the Space has had no company (`peersPending`) for a whole `PEERS_PENDING_DELAY_MS`,
// and leaves at once when anyone but the reader is reachable.

import { useEffect, useMemo, useState } from "react";

import { peersPending, type MemberView } from "./memberSections";

/** How long a Space must stay without company before the panel says so. */
export const PEERS_PENDING_DELAY_MS = 5_000;

/** A condition reported to `set`, and how it reaches `onChange` (see {@link createDelayedFlag}). */
export interface DelayedFlag {
  /** Reports whether the condition holds now; repeating the current value changes nothing. */
  set(active: boolean): void;
  /** Cancels a delay in flight; the flag reports nothing more until `set` is called again. */
  dispose(): void;
}

/**
 * A debounced condition (a logic timer, never a poll): once `set(true)` has
 * held for `delayMs` without a `set(false)` in between, `onChange(true)` runs;
 * `set(false)` runs `onChange(false)` at once when the flag was shown, and
 * cancels the delay otherwise, so a condition that flickers back inside the
 * delay never shows.
 */
export function createDelayedFlag(
  delayMs: number,
  onChange: (shown: boolean) => void,
): DelayedFlag {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let shown = false;
  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  return {
    set(active) {
      if (!active) {
        cancel();
        if (shown) {
          shown = false;
          onChange(false);
        }
        return;
      }
      if (shown || timer !== null) return;
      timer = setTimeout(() => {
        timer = null;
        shown = true;
        onChange(true);
      }, delayMs);
    },
    dispose: cancel,
  };
}

/**
 * Whether the panel should tell the reader that nobody else is reachable:
 * the rule (`peersPending`, over the views the list shows) held for
 * `PEERS_PENDING_DELAY_MS`. It turns false in the render that finds someone
 * reachable, not a frame after.
 */
export function usePeersPending(views: readonly MemberView[]): boolean {
  const pending = useMemo(() => peersPending(views), [views]);
  const [shown, setShown] = useState(false);
  const [flag] = useState(() => createDelayedFlag(PEERS_PENDING_DELAY_MS, setShown));
  useEffect(() => flag.dispose, [flag]);
  useEffect(() => {
    flag.set(pending);
  }, [flag, pending]);
  return pending && shown;
}
