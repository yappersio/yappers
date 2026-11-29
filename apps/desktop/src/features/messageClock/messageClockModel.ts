// #37: when the clock notice shows, and how it says the offset. The backend reports how far this
// device's clock is off against our servers or, without them, signed peer times (positive:
// behind) once that is worth telling; the notice shows at most once a day, from 10 s on. Pure
// rules, tested on their own.

export const CLOCK_NOTICE_THRESHOLD_MS = 10_000;
export const CLOCK_NOTICE_EVERY_MS = 24 * 60 * 60 * 1_000;

/** Whether the notice shows now for `offsetMs`, given when it last showed (`null`: never). */
export function clockNoticeDue(offsetMs: number | null, lastShownMs: number | null, nowMs: number): boolean {
  if (offsetMs === null || Math.abs(offsetMs) < CLOCK_NOTICE_THRESHOLD_MS) return false;
  return lastShownMs === null || nowMs - lastShownMs >= CLOCK_NOTICE_EVERY_MS || lastShownMs > nowMs;
}

/** The offset as one rounded amount: seconds under two minutes, minutes under two hours, else hours. */
export function clockAmountParts(offsetMs: number): { unit: "second" | "minute" | "hour"; value: number } {
  const seconds = Math.round(Math.abs(offsetMs) / 1_000);
  if (seconds < 120) return { unit: "second", value: seconds };
  const minutes = Math.round(seconds / 60);
  if (minutes < 120) return { unit: "minute", value: minutes };
  return { unit: "hour", value: Math.round(minutes / 60) };
}

export type ClockPlatform = "windows" | "macos" | "linux" | "android" | "ios";

/** The platform whose steps the help shows, from the user agent. */
export function clockPlatform(userAgent: string): ClockPlatform {
  if (/Android/iu.test(userAgent)) return "android";
  if (/iPhone|iPad|iPod/iu.test(userAgent)) return "ios";
  if (/Windows/iu.test(userAgent)) return "windows";
  if (/Mac OS X|Macintosh/iu.test(userAgent)) return "macos";
  return "linux";
}
