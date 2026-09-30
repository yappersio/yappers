// How the invite dialog says when a code stops working (test round 1, wave 3, T41), pure: the time
// left as a whole number of the largest unit that fits, rounded down so a code is never promised
// more life than it has. The catalog turns it into words; the exact end shows beside it.

export type Remaining =
  | { unit: "expired" }
  | { unit: "minutes" | "hours" | "days"; count: number };

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

/** The longest a timer can wait (a larger delay fires at once). */
const MAX_TIMER_MS = 2_147_483_647;

/** The time left until `expiresAtMs` at `nowMs` (pure). */
export function remainingTime(expiresAtMs: number, nowMs: number): Remaining {
  const left = expiresAtMs - nowMs;
  if (left <= 0) return { unit: "expired" };
  if (left >= DAY_MS) return { unit: "days", count: Math.floor(left / DAY_MS) };
  if (left >= HOUR_MS) return { unit: "hours", count: Math.floor(left / HOUR_MS) };
  return { unit: "minutes", count: Math.max(1, Math.floor(left / MINUTE_MS)) };
}

/** How long to wait before the code has expired (at least a moment, at most a timer can wait). */
export function expiryTimerDelay(expiresAtMs: number, nowMs: number): number {
  return Math.min(Math.max(expiresAtMs - nowMs, 0) + 50, MAX_TIMER_MS);
}
