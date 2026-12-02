import type { PresenceActivity } from "./presenceActivity";

/** Presentation accepts privacy-filtered evidence; physical transport is never a friend-online fallback. */
export interface PersonPresence {
  state: "online" | "offline" | "unknown";
  /** A hidden tombstone forbids every last-seen fallback. */
  hidden: boolean;
  lastSeenMs: number | null;
  /** What the person shared; absent or null when nothing is shared. */
  activity?: PresenceActivity | null;
}
export interface PresenceText {
  online: string;
  offline: string;
  lastSeen(ago: string): string;
  lastSeenNow: string;
}
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;
export function lastSeenAgo(nowMs: number, seenMs: number): { value: number; unit: "minute" | "hour" | "day" } | "now" {
  const elapsed = nowMs - seenMs;
  if (elapsed < MINUTE) return "now";
  if (elapsed < HOUR) return { value: Math.floor(elapsed / MINUTE), unit: "minute" };
  if (elapsed < DAY) return { value: Math.floor(elapsed / HOUR), unit: "hour" };
  return { value: Math.floor(elapsed / DAY), unit: "day" };
}
const relativeTimes = new Map<string, Intl.RelativeTimeFormat>();
export function lastSeenText(nowMs: number, seenMs: number | null, locale: string, text: PresenceText): string | null {
  if (seenMs === null || !Number.isSafeInteger(seenMs) || seenMs < 0 || !Number.isFinite(nowMs)) return null;
  const ago = lastSeenAgo(nowMs, seenMs);
  if (ago === "now") return text.lastSeenNow;
  let format = relativeTimes.get(locale);
  if (format === undefined) {
    format = new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "long" });
    relativeTimes.set(locale, format);
  }
  return text.lastSeen(format.format(-ago.value, ago.unit));
}

const shortRelativeTimes = new Map<string, Intl.RelativeTimeFormat>();
/**
 * When an offline person was last seen, short ("2h ago", `now` under a minute), for
 * a list under an "Offline" heading (test 0.0.1 #28); null without a usable time.
 */
export function shortLastSeen(nowMs: number, seenMs: number | null, locale: string, now: string): string | null {
  if (seenMs === null || !Number.isSafeInteger(seenMs) || seenMs < 0 || !Number.isFinite(nowMs)) return null;
  const ago = lastSeenAgo(nowMs, seenMs);
  if (ago === "now") return now;
  let format = shortRelativeTimes.get(locale);
  if (format === undefined) {
    format = new Intl.RelativeTimeFormat(locale, { numeric: "always", style: "narrow" });
    shortRelativeTimes.set(locale, format);
  }
  return format.format(-ago.value, ago.unit);
}

export function personPresenceLabel(presence: PersonPresence | null, chosenStatus: string | null,
  nowMs: number, locale: string, text: PresenceText): { label: string; dot: "online" | "offline" | null } {
  if (presence === null || presence.state === "unknown") return { label: text.offline, dot: null };
  if (presence.state === "online" && !presence.hidden) {
    return { label: chosenStatus !== null && chosenStatus.trim() !== "" ? chosenStatus : text.online, dot: "online" };
  }
  const seen = presence.hidden ? null : lastSeenText(nowMs, presence.lastSeenMs, locale, text);
  return { label: seen === null ? text.offline : `${text.offline} · ${seen}`, dot: "offline" };
}
