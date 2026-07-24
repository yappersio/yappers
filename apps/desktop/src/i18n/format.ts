export interface ByteUnits {
  byte: string;
  kibibyte: string;
  mebibyte: string;
  gibibyte: string;
}

export function formatNumber(
  value: number,
  localeTag: string,
  maximumFractionDigits = 1,
): string {
  return new Intl.NumberFormat(localeTag, { maximumFractionDigits }).format(value);
}

export function formatDateTime(value: number | null, localeTag: string): string {
  if (value === null) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "—";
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
  return `${formatNumber(bytes / 1_073_741_824, localeTag)} ${units.gibibyte}`;
}
