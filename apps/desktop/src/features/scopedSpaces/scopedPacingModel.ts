// P-MODERATION-SCALE as the desktop offers it, pure of React: the choices a
// moderator picks from (a purge's window, a prune's age, a channel's slow
// mode, the Space's new-member wait) and the composer's own pacing, which
// mirrors the rules every device judges a message by (the rate limit of 5
// messages in 5 seconds per channel, slow mode, the new-member wait), so an
// honest composer never sends what would show nowhere.

import type { ScopedPurgeWindow, ScopedSendPace, ScopedSendPacing } from "../../bridge/scopedModerationBridge";

/** A ban's purge choice: none, or a window. */
export type ScopedBanPurgeChoice = ScopedPurgeWindow | "none";

export const SCOPED_BAN_PURGE_CHOICES: readonly ScopedBanPurgeChoice[] = ["none", "hour", "day", "week", "all"];
export const SCOPED_PURGE_CHOICES: readonly ScopedPurgeWindow[] = ["hour", "day", "week", "all"];

/** Slow-mode intervals in seconds, as Discord offers them; 0 is off. */
export const SCOPED_SLOW_MODE_CHOICES: readonly number[] = [
  0, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 21_600,
];

/** New-member waits in minutes; 0 is off, the default. */
export const SCOPED_NEW_MEMBER_WAIT_CHOICES: readonly number[] = [0, 5, 10, 30];

/** How old content a prune deletes, by age. */
export const SCOPED_PRUNE_AGES = ["month", "quarter", "half", "year"] as const;
export type ScopedPruneAge = (typeof SCOPED_PRUNE_AGES)[number];

const DAY_MS = 86_400_000;
const PRUNE_AGE_DAYS: Record<ScopedPruneAge, number> = { month: 30, quarter: 90, half: 182, year: 365 };

/** The cutoff a prune of `age` signed at `nowMs` names: content signed before it goes. */
export function scopedPruneCutoffMs(age: ScopedPruneAge, nowMs: number): number {
  return Math.max(1, nowMs - PRUNE_AGE_DAYS[age] * DAY_MS);
}

/** The backend's rate limit: a sixth message within this window of the five before it shows nowhere. */
export const SCOPED_RATE_LIMIT_CREATES = 5;
export const SCOPED_RATE_LIMIT_WINDOW_MS = 5_000;

/** What the composer knows of its own pacing: the backend's word, then its own sends since. */
export interface ScopedComposerPacing {
  slowModeSeconds: number;
  exempt: boolean;
  /** The wait the backend reported, if any. */
  reported: { pace: ScopedSendPace; untilMs: number } | null;
  /** This composer's own sends since the report, oldest first, at most the rate limit's count. */
  sent: readonly number[];
}

export function composerPacingOf(pacing: ScopedSendPacing): ScopedComposerPacing {
  return {
    slowModeSeconds: pacing.slowModeSeconds,
    exempt: pacing.exempt,
    reported: pacing.wait,
    sent: [],
  };
}

/** The pacing once this composer sent a message at `atMs`. */
export function composerPacingAfterSend(pacing: ScopedComposerPacing, atMs: number): ScopedComposerPacing {
  const sent = [...pacing.sent, atMs].slice(-SCOPED_RATE_LIMIT_CREATES);
  return { ...pacing, sent };
}

/** How long the composer's next message waits at `nowMs`, and why; `null` when it may send now. */
export function composerWait(
  pacing: ScopedComposerPacing,
  nowMs: number,
): { pace: ScopedSendPace; untilMs: number } | null {
  if (pacing.exempt) return null;
  const waits: { pace: ScopedSendPace; untilMs: number }[] = [];
  if (pacing.reported !== null) waits.push(pacing.reported);
  const last = pacing.sent[pacing.sent.length - 1];
  if (last !== undefined && pacing.slowModeSeconds > 0) {
    waits.push({ pace: "slowMode", untilMs: last + pacing.slowModeSeconds * 1_000 });
  }
  if (pacing.sent.length >= SCOPED_RATE_LIMIT_CREATES) {
    waits.push({ pace: "tooFast", untilMs: pacing.sent[0]! + SCOPED_RATE_LIMIT_WINDOW_MS });
  }
  const open = waits.filter((wait) => wait.untilMs > nowMs);
  if (open.length === 0) return null;
  return open.reduce((latest, wait) => (wait.untilMs > latest.untilMs ? wait : latest));
}

/** A wait left as whole minutes and seconds, rounded up to the next second. */
export function waitParts(leftMs: number): { minutes: number; seconds: number } {
  const total = Math.max(0, Math.ceil(leftMs / 1_000));
  return { minutes: Math.floor(total / 60), seconds: total % 60 };
}
