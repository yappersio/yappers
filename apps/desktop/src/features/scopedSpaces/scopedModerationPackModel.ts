// The moderation pack as the desktop offers it, pure of React: a member's timeout (its choices and the
// time left, told short), the members panel's multi-select and the report of a mass removal, and the
// join guard's choices (a join rate, the raid shortcut's windows).

import {
  SCOPED_MASS_DENY_MAX,
  SCOPED_MASS_DENY_SKIP_REASONS,
  type ScopedMassDenyResult,
  type ScopedMassDenySkipReason,
  type ScopedMemberTimeout,
} from "../../bridge/scopedModerationBridge";

// -- a member's timeout ----------------------------------------------------------------------------

/** The timeout the picker starts on. */
export const SCOPED_TIMEOUT_DEFAULT_MS = 600_000;

/** What is left of a timeout, in the coarsest whole unit that still holds it (rounded up). */
export interface ScopedTimeoutLeft {
  unit: "day" | "hour" | "minute" | "second";
  value: number;
}

/** The time `leftMs` leaves, or `null` once none is left. */
export function timeoutLeftParts(leftMs: number): ScopedTimeoutLeft | null {
  const seconds = Math.ceil(leftMs / 1_000);
  if (seconds <= 0) return null;
  if (seconds < 60) return { unit: "second", value: seconds };
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return { unit: "minute", value: minutes };
  const hours = Math.ceil(minutes / 60);
  if (hours < 24) return { unit: "hour", value: hours };
  return { unit: "day", value: Math.ceil(hours / 24) };
}

/** The Space's running timeouts by account, as the moderation answer lists them. */
export function timeoutsByAccount(timedOut: readonly ScopedMemberTimeout[]): ReadonlyMap<string, number> {
  return new Map(timedOut.map((timeout) => [timeout.accountId, timeout.untilMs]));
}

/**
 * When a timeout ends, as the composer says it: the time of day while it ends today, else the date
 * with it. `timeZone` is the reader's own unless a test names one.
 */
export function timeoutUntilText(untilMs: number, nowMs: number, localeTag: string, timeZone?: string): string {
  const day = new Intl.DateTimeFormat(localeTag, { dateStyle: "short", ...(timeZone === undefined ? {} : { timeZone }) });
  const sameDay = day.format(untilMs) === day.format(nowMs);
  return new Intl.DateTimeFormat(localeTag, {
    ...(sameDay ? {} : { dateStyle: "medium" }),
    timeStyle: "short",
    ...(timeZone === undefined ? {} : { timeZone }),
  }).format(untilMs);
}

// -- the members panel's multi-select ----------------------------------------------------------------

/** The accounts ticked in the members panel, and the one the next shift-click ranges from. */
export interface ScopedMemberSelection {
  selected: ReadonlySet<string>;
  anchor: string | null;
}

export const EMPTY_MEMBER_SELECTION: ScopedMemberSelection = { selected: new Set(), anchor: null };

/** Whether a member can be ticked: never the reader itself or the Space's owner. */
export function canSelectMember(member: { isLocal: boolean; isOwner: boolean }): boolean {
  return !member.isLocal && !member.isOwner;
}

/**
 * The selection after a click on `accountId` of the rows `ordered` (the selectable ones, in the order
 * the list shows them): a plain click flips it; with `range`, every row between the last click and
 * this one takes the state this click gives it. A row that cannot be ticked changes nothing.
 */
export function toggleMemberSelection(
  state: ScopedMemberSelection,
  ordered: readonly string[],
  accountId: string,
  range: boolean,
): ScopedMemberSelection {
  const at = ordered.indexOf(accountId);
  if (at < 0) return state;
  const selecting = !state.selected.has(accountId);
  const from = range && state.anchor !== null ? ordered.indexOf(state.anchor) : -1;
  const ids = from < 0 ? [accountId] : ordered.slice(Math.min(from, at), Math.max(from, at) + 1);
  const selected = new Set(state.selected);
  for (const id of ids) {
    if (selecting) selected.add(id);
    else selected.delete(id);
  }
  return { selected, anchor: accountId };
}

/** The selection without the accounts `allowed` no longer holds (a member who left); the same object when none went. */
export function pruneMemberSelection(
  state: ScopedMemberSelection,
  allowed: ReadonlySet<string>,
): ScopedMemberSelection {
  const kept = [...state.selected].filter((id) => allowed.has(id));
  if (kept.length === state.selected.size && (state.anchor === null || allowed.has(state.anchor))) return state;
  return { selected: new Set(kept), anchor: state.anchor !== null && allowed.has(state.anchor) ? state.anchor : null };
}

/** `accountIds` in batches of at most one mass removal takes. */
export function massDenyBatches(accountIds: readonly string[]): string[][] {
  const batches: string[][] = [];
  for (let at = 0; at < accountIds.length; at += SCOPED_MASS_DENY_MAX) {
    batches.push(accountIds.slice(at, at + SCOPED_MASS_DENY_MAX));
  }
  return batches;
}

/** The results of several batches as one. */
export function mergeMassDeny(results: readonly ScopedMassDenyResult[]): ScopedMassDenyResult {
  return {
    denied: results.flatMap((result) => result.denied),
    skipped: results.flatMap((result) => result.skipped),
  };
}

/** What a mass removal did, counted: how many went, how many were skipped, and the skips by reason (reasons that happened only). */
export interface ScopedMassDenySummary {
  denied: number;
  skipped: number;
  byReason: { reason: ScopedMassDenySkipReason; count: number }[];
}

export function summarizeMassDeny(result: ScopedMassDenyResult): ScopedMassDenySummary {
  const byReason = SCOPED_MASS_DENY_SKIP_REASONS.map((reason) => ({
    reason,
    count: result.skipped.filter((entry) => entry.reason === reason).length,
  })).filter((entry) => entry.count > 0);
  return { denied: result.denied.length, skipped: result.skipped.length, byReason };
}

// -- the join guard ------------------------------------------------------------------------------------

/** The joins a join rate may allow, and the minutes it may be counted over. */
export const SCOPED_JOIN_RATE_JOINS: readonly number[] = [5, 10, 20, 50];
export const SCOPED_JOIN_RATE_MINUTES: readonly number[] = [1, 5, 10, 60];

/** The window a join rate gets when the reader turns it on. */
export const SCOPED_JOIN_RATE_DEFAULT_MINUTES = 10;

/** How far back the raid shortcut bans, in minutes. */
export const SCOPED_RAID_WINDOWS_MINUTES: readonly number[] = [10, 30, 60, 1_440];

/** A join rate: at most `maxJoins` per `perMinutes`, both 0 for none. */
export interface ScopedJoinRate {
  maxJoins: number;
  perMinutes: number;
}

/** The rate after the reader changes its joins (0 turns it off) or its window (needs a rate on). */
export function joinRateAfter(
  current: ScopedJoinRate,
  change: { maxJoins: number } | { perMinutes: number },
): ScopedJoinRate {
  if ("maxJoins" in change) {
    if (change.maxJoins === 0) return { maxJoins: 0, perMinutes: 0 };
    return {
      maxJoins: change.maxJoins,
      perMinutes: current.perMinutes > 0 ? current.perMinutes : SCOPED_JOIN_RATE_DEFAULT_MINUTES,
    };
  }
  return current.maxJoins === 0 ? current : { maxJoins: current.maxJoins, perMinutes: change.perMinutes };
}
