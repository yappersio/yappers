// Mobile news that is not live (0.0.1 mobile polish m2, m12). While the app is closed or in the
// background the native side announces new messages: the push wake on a closed app, Rust's
// background notifier (one updated notice per conversation) while Android keeps the process.
// When the app comes back, its own catch-up sees those messages again; announcing them once more
// re-posted notifications with their sound, one per message. Such news stays silent here: the
// inbox and unread badges still count it, but it plays no sound and posts no notification.
//
// News is "away" when it was written before this run started (the app was closed), or while the
// app was hidden, once it is back. A message written while the app is still hidden is not away
// yet, so an iOS webview that still runs in the background keeps notifying as before. News is
// "catch-up" when it reached this device long after it was written: a mailbox drain or a sync
// backfill of old messages, never a live one.

import type { Delivery } from "./notificationDecision";

/** The hidden periods remembered; older ones are long caught up. */
const MAX_PERIODS = 16;
/** A message received this long after it was written came through a catch-up. Above the
 * clock skew devices allow each other, so a live message from a skewed clock still notifies. */
export const CATCH_UP_LAG_MS = 2 * 60_000;

export interface AwayWindows {
  /** The app left the screen at `atMs`. */
  hidden(atMs: number): void;
  /** The app is on screen again at `atMs`. */
  shown(atMs: number): void;
  /**
   * Whether news written at `createdAtMs` and received at `arrivedAtMs` (when known) is away or
   * catch-up news, for a run started at `runStartedAtMs`.
   */
  isAway(createdAtMs: number, arrivedAtMs: number | null, runStartedAtMs: number): boolean;
}

export function createAwayWindows(): AwayWindows {
  const periods: { since: number; until: number }[] = [];
  let hiddenSince: number | null = null;
  return {
    hidden(atMs) {
      if (hiddenSince === null) hiddenSince = atMs;
    },
    shown(atMs) {
      if (hiddenSince === null) return;
      periods.push({ since: hiddenSince, until: Math.max(atMs, hiddenSince) });
      if (periods.length > MAX_PERIODS) periods.shift();
      hiddenSince = null;
    },
    isAway(createdAtMs, arrivedAtMs, runStartedAtMs) {
      if (createdAtMs < runStartedAtMs) return true;
      if (arrivedAtMs !== null && arrivedAtMs - createdAtMs > CATCH_UP_LAG_MS) return true;
      return periods.some((period) => createdAtMs >= period.since && createdAtMs <= period.until);
    },
  };
}

/** A delivery with no sound and no notification; nothing stays nothing. */
export function quietDelivery(delivery: Delivery | null): Delivery | null {
  return delivery === null ? null : { ...delivery, toast: false, sound: null };
}
