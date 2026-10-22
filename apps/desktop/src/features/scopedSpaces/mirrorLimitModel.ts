// A Space mirror's storage limit as the settings slider shows it: preset stops, then Unlimited,
// then Custom, where the user types any whole number of GB (at least 1, no upper cap beyond what
// stays an exact byte count). A GB here is the byte formatter's: 1024^3 bytes.

export const GIB = 1_073_741_824;
export const MIRROR_LIMIT_PRESETS_GB: readonly number[] = [5, 10, 25, 50, 100, 250];
/** What a Space newly mirrored, or Custom chosen from Unlimited, starts at. */
export const DEFAULT_MIRROR_LIMIT_GB = 25;
/** The largest custom limit whose bytes are still an exact integer. */
export const MAX_CUSTOM_LIMIT_GB = Math.floor(Number.MAX_SAFE_INTEGER / GIB);
export const UNLIMITED_STOP = MIRROR_LIMIT_PRESETS_GB.length;
export const CUSTOM_STOP = UNLIMITED_STOP + 1;

/** The stop `limitBytes` (null: unlimited) shows at; `custom` keeps Custom chosen on a preset's value. */
export function stopForLimit(limitBytes: number | null, custom: boolean): number {
  if (limitBytes === null) return UNLIMITED_STOP;
  const preset = MIRROR_LIMIT_PRESETS_GB.findIndex(gb => gb * GIB === limitBytes);
  return custom || preset === -1 ? CUSTOM_STOP : preset;
}

/** The limit in bytes a stop selects (null: unlimited); Custom takes `customGb`, or the default. */
export function limitForStop(stop: number, customGb: number): number | null {
  if (stop === UNLIMITED_STOP) return null;
  if (stop === CUSTOM_STOP) return customLimitBytes(customGb) ?? DEFAULT_MIRROR_LIMIT_GB * GIB;
  return (MIRROR_LIMIT_PRESETS_GB[stop] ?? DEFAULT_MIRROR_LIMIT_GB) * GIB;
}

/** The whole GB the Custom field starts at for `limitBytes`: rounded up, the default when unlimited. */
export function customGbFor(limitBytes: number | null): number {
  if (limitBytes === null) return DEFAULT_MIRROR_LIMIT_GB;
  return Math.min(MAX_CUSTOM_LIMIT_GB, Math.max(1, Math.ceil(limitBytes / GIB)));
}

/** The bytes of a typed custom limit, or null when it is not a whole number of GB from 1 up. */
export function customLimitBytes(gb: number): number | null {
  return Number.isInteger(gb) && gb >= 1 && gb <= MAX_CUSTOM_LIMIT_GB ? gb * GIB : null;
}
