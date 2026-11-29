export interface ByteUnits {
  byte: string;
  kibibyte: string;
  mebibyte: string;
  gibibyte: string;
  tebibyte: string;
}

export function formatNumber(
  value: number,
  localeTag: string,
  maximumFractionDigits = 1,
): string {
  return new Intl.NumberFormat(localeTag, { maximumFractionDigits }).format(value);
}

/**
 * The hour and minute of a clock time in the language's own style ("2:32 PM", "14:32"): a 24-hour
 * clock always writes two hour digits ("00:11"; test 0.0.1 #31), a 12-hour one writes the hour as
 * the locale does. `timeZone` is an IANA name; left out, the device's own zone.
 */
export function clockTimeFormat(localeTag: string, timeZone?: string): Intl.DateTimeFormat {
  const cycle = new Intl.DateTimeFormat(localeTag, { hour: "numeric" }).resolvedOptions().hourCycle;
  const hour = cycle === "h23" || cycle === "h24" ? "2-digit" : "numeric";
  return new Intl.DateTimeFormat(localeTag, { hour, minute: "2-digit", timeZone });
}

/** The calendar date in the language's own style ("22 Jul 2026"); `null` reads as a dash. */
export function formatDate(value: number | null, localeTag: string): string {
  if (value === null) return "–";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "–";
  return new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }).format(date);
}

export function formatDateTime(value: number | null, localeTag: string): string {
  if (value === null) return "–";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "–";
  return new Intl.DateTimeFormat(localeTag, {
    dateStyle: "short",
    timeStyle: "medium",
  }).format(date);
}

export function formatBytes(
  value: number,
  localeTag: string,
  units: ByteUnits,
): string {
  const bytes = Math.max(0, value);
  if (bytes < 1_024) return `${formatNumber(bytes, localeTag, 0)} ${units.byte}`;
  if (bytes < 1_048_576) {
    return `${formatNumber(bytes / 1_024, localeTag)} ${units.kibibyte}`;
  }
  if (bytes < 1_073_741_824) {
    return `${formatNumber(bytes / 1_048_576, localeTag)} ${units.mebibyte}`;
  }
  if (bytes < 1_099_511_627_776) {
    return `${formatNumber(bytes / 1_073_741_824, localeTag)} ${units.gibibyte}`;
  }
  return `${formatNumber(bytes / 1_099_511_627_776, localeTag)} ${units.tebibyte}`;
}
