// P-MODERATION-SCALE as the desktop offers it, pure of React: the choices a
// moderator picks from (a purge's window, a prune's age, a channel's slow
// mode, the Space's new-member wait) and the composer's own pacing, which
// mirrors the rules every device judges a message by (the rate limit of 5
// messages in 5 seconds per channel, slow mode, the new-member wait), so an
// honest composer never sends what would show nowhere.

import type { ScopedPurgeWindow, ScopedSendPace, ScopedSendPacing } from "../../bridge/scopedModerationBridge";

import { timeoutUntilText } from "./scopedModerationPackModel";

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
  /** #56: when the reader's newcomer limits end, while it is on them. */
  newcomerUntilMs: number | null;
}

export function composerPacingOf(pacing: ScopedSendPacing): ScopedComposerPacing {
  return {
    slowModeSeconds: pacing.slowModeSeconds,
    exempt: pacing.exempt,
    reported: pacing.wait,
    sent: [],
    newcomerUntilMs: pacing.newcomerUntilMs,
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

/** Whether a wait leaves the composer no text to type: a new member's wait, a timeout and an unfinished onboarding. */
export function paceLocksComposer(pace: ScopedSendPace): boolean {
  return pace === "newMemberWait" || pace === "timedOut" || pace === "onboardingPending";
}

/** The words a wait is told in (`scopedSpaces`): a count-down for the first three, the end time for a timeout. */
export interface ComposerPaceText {
  waitTime(minutes: number, seconds: number): string;
  composerTooFast(wait: string): string;
  composerSlowModeWait(wait: string): string;
  composerNewMemberWait(wait: string): string;
  composerTimedOut(until: string): string;
  composerOnboardingPending: string;
}

/** The line the composer shows for a wait: a timeout says when it ends, an unfinished onboarding that it must be finished, the others how long is left. */
export function composerPaceLine(
  wait: { pace: ScopedSendPace; leftMs: number; untilMs: number },
  localeTag: string,
  text: ComposerPaceText,
): string {
  if (wait.pace === "timedOut") {
    return text.composerTimedOut(timeoutUntilText(wait.untilMs, wait.untilMs - wait.leftMs, localeTag));
  }
  if (wait.pace === "onboardingPending") return text.composerOnboardingPending;
  const left = waitParts(wait.leftMs);
  const time = text.waitTime(left.minutes, left.seconds);
  if (wait.pace === "tooFast") return text.composerTooFast(time);
  return wait.pace === "slowMode" ? text.composerSlowModeWait(time) : text.composerNewMemberWait(time);
}

// -- #56: the newcomer limits, told before a send, not after --------------------------------------

/** `hub_room::NEWCOMER_MENTIONS`: the most mentions a newcomer's message may hold. */
export const SCOPED_NEWCOMER_MENTIONS = 3;

/** How long the reader's newcomer limits still run at `nowMs`; `null` when it is not on them. */
export function newcomerLeftMs(pacing: ScopedComposerPacing | null, nowMs: number): number | null {
  if (pacing === null || pacing.exempt || pacing.newcomerUntilMs === null) return null;
  const left = pacing.newcomerUntilMs - nowMs;
  return left > 0 ? left : null;
}

/** Whether `text` holds a web address, as the backend reads one (`probation.rs`). */
export function carriesLink(text: string): boolean {
  const lower = text.toLowerCase();
  return lower.includes("http://") || lower.includes("https://") || lower.includes("www.");
}

/** How many mentions `text` holds, as the backend counts them: an `@` that starts a word, then a letter, digit or `_`. */
export function mentionCount(text: string): number {
  const word = /[\p{L}\p{N}_]/u;
  const chars = [...text];
  let count = 0;
  for (let index = 0; index < chars.length; index += 1) {
    const before = index === 0 ? undefined : chars[index - 1]!;
    const startsWord = before === undefined || (!word.test(before) && before !== ".");
    const next = chars[index + 1];
    if (chars[index] === "@" && startsWord && next !== undefined && word.test(next)) count += 1;
  }
  return count;
}

/** What a newcomer's draft carries that probation refuses: a link first, then too many mentions. */
export function newcomerBlock(text: string): "link" | "mentions" | null {
  if (carriesLink(text)) return "link";
  if (mentionCount(text) > SCOPED_NEWCOMER_MENTIONS) return "mentions";
  return null;
}

/** A newcomer wait left as whole hours (rounded up) from an hour on, else whole minutes. */
export function newcomerLeftParts(leftMs: number): { unit: "hour" | "minute"; value: number } {
  const minutes = Math.max(1, Math.ceil(leftMs / 60_000));
  return minutes >= 60 ? { unit: "hour", value: Math.ceil(minutes / 60) } : { unit: "minute", value: minutes };
}
