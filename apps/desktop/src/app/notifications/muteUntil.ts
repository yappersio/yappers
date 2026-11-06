// Timed mutes (test round 2026-11-05 #44): "mute for 15 min / 1 h / 8 h / 24 h". A mute stays in
// its list (`mutedSpaces`, `mutedChannels`) or, for a direct chat, in no list at all; the
// `mutedUntil` record of the preferences document holds the epoch-millisecond instant a timed mute
// ends at, under `spaceMuteKey`, `channelMuteUntilKey` or `chatMuteKey`. A mute without an entry
// there lasts until the person turns it back on. Every check compares with the current time, and
// the preferences store sweeps the ended ones out at the instant the earliest of them ends.

export type MuteDuration = "15m" | "1h" | "8h" | "24h" | "forever";

export const MUTE_DURATIONS: readonly MuteDuration[] = ["15m", "1h", "8h", "24h", "forever"];

const MINUTE_MS = 60_000;
const DURATION_MS: Readonly<Record<Exclude<MuteDuration, "forever">, number>> = {
  "15m": 15 * MINUTE_MS,
  "1h": 60 * MINUTE_MS,
  "8h": 8 * 60 * MINUTE_MS,
  "24h": 24 * 60 * MINUTE_MS,
};

export const MAX_TIMED_MUTES = 768;
const MAX_KEY_LENGTH = 220;

export type MutedUntil = Readonly<Record<string, number>>;

export const spaceMuteKey = (spaceId: string): string => `space:${spaceId}`;
export const channelMuteUntilKey = (muteKey: string): string => `channel:${muteKey}`;
/** `chatKey` is `dm:<peer>` or `group:<id>`. */
export const chatMuteKey = (chatKey: string): string => `chat:${chatKey}`;

/** The instant a mute for `duration` started at `now` ends; `null` is "until turned back on". */
export function muteEndsAt(duration: MuteDuration, now: number): number | null {
  return duration === "forever" ? null : now + DURATION_MS[duration];
}

/** Whether the timed mute stored under `key` still runs at `now`. */
export function timedMuteActive(until: MutedUntil, key: string, now: number): boolean {
  const end = until[key];
  return end !== undefined && end > now;
}

/**
 * Whether a list-held mute is in force: in the list, and not past its end when it has one. A
 * Space or channel that is in its list without an entry is muted until turned back on.
 */
export function listMuteActive(
  list: readonly string[],
  until: MutedUntil,
  listKey: string,
  untilKey: string,
  now: number,
): boolean {
  if (!list.includes(listKey)) return false;
  const end = until[untilKey];
  return end === undefined || end > now;
}

/** The remaining time of a timed mute, `null` when none runs. */
export function muteRemainingMs(until: MutedUntil, key: string, now: number): number | null {
  const end = until[key];
  return end !== undefined && end > now ? end - now : null;
}

export type RemainingUnit = "minutes" | "hours";

/** The remaining time as one rounded-up figure of minutes (under an hour) or hours. */
export function remainingParts(remainingMs: number): { unit: RemainingUnit; amount: number } {
  const minutes = Math.max(1, Math.ceil(remainingMs / MINUTE_MS));
  return minutes < 60
    ? { unit: "minutes", amount: minutes }
    : { unit: "hours", amount: Math.ceil(minutes / 60) };
}

/** The earliest end among the timed mutes, `null` with none. */
export function nextMuteEnd(until: MutedUntil): number | null {
  let earliest: number | null = null;
  for (const end of Object.values(until)) if (earliest === null || end < earliest) earliest = end;
  return earliest;
}

/** The record without the mutes that ended by `now`, plus the keys that ended; same object if none. */
export function sweepEnded(
  until: MutedUntil,
  now: number,
): { until: MutedUntil; ended: readonly string[] } {
  const ended = Object.keys(until).filter((key) => until[key]! <= now);
  if (ended.length === 0) return { until, ended };
  const kept: Record<string, number> = {};
  for (const [key, end] of Object.entries(until)) if (end > now) kept[key] = end;
  return { until: kept, ended };
}

/** Strict parse of the stored record: `null` when it is not exactly instants under bounded keys. */
export function parseMutedUntil(input: unknown): MutedUntil | null {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const entries = Object.entries(input as Record<string, unknown>);
  if (entries.length > MAX_TIMED_MUTES) return null;
  const parsed: Record<string, number> = {};
  for (const [key, end] of entries) {
    if (key.length === 0 || key.length > MAX_KEY_LENGTH) return null;
    if (typeof end !== "number" || !Number.isSafeInteger(end) || end <= 0) return null;
    parsed[key] = end;
  }
  return parsed;
}
