// #37: when the clock notice shows, and how it says the offset. The backend reports how far this
// device's clock is off against our servers or, without them, signed peer times (positive:
// behind) once that is worth telling; the notice shows at most once a day, from 10 s on. Pure
// rules, tested on their own.

import type { AppSettingsPlatform } from "../../shared/platform/appSettings";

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

/** The Windows date and time page, exactly as the opener allow-list names it. */
export const WINDOWS_DATE_TIME_URL = "ms-settings:dateandtime";
/** The macOS Date & Time settings pane, exactly as the opener allow-list names it. */
export const MACOS_DATE_TIME_URL = "x-apple.systempreferences:com.apple.Date-Time-Settings.extension";

/**
 * Where "Open date & time settings" goes on `platform`: an OS settings link on Windows and
 * macOS, the Android date settings through the native bridge, or nothing where no page can be
 * opened (Linux has no standard one, iOS no deep link), so only the steps show there.
 */
export type ClockSettingsTarget = { kind: "url"; url: string } | { kind: "android" } | null;

export function clockSettingsTarget(platform: AppSettingsPlatform): ClockSettingsTarget {
  switch (platform) {
    case "windows":
      return { kind: "url", url: WINDOWS_DATE_TIME_URL };
    case "macos":
      return { kind: "url", url: MACOS_DATE_TIME_URL };
    case "android":
      return { kind: "android" };
    case "ios":
    case "linux":
      return null;
  }
}
