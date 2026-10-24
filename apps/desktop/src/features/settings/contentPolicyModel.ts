import type {
  ContentConditionPolicy,
  ContentResourcePolicyInput,
  ContentResourceSettings,
} from "../../bridge/backend";
import type { NativeSessionBinding } from "../../bridge/sessionBinding";

export interface ContentSettingsDraft {
  enabled: boolean;
  paused: boolean;
  maxDiskBytes: number;
  maxContentCount: number;
  maxServeConcurrency: number;
  maxUploadMiBPerSecond: number;
  networkCondition: ContentConditionPolicy;
  batteryCondition: ContentConditionPolicy;
}

const GIB = 1_073_741_824;

/** The cache size "Unlimited" saves: the native settings' highest, past any disk. */
export const UNLIMITED_CACHE_BYTES = Number.MAX_SAFE_INTEGER;

/** The cache sizes the Settings page offers for copies of others' files, in bytes. */
export const CACHE_SIZE_CHOICES: readonly number[] = [
  0,
  GIB,
  2 * GIB,
  5 * GIB,
  10 * GIB,
  UNLIMITED_CACHE_BYTES,
];

/**
 * The cache sizes to offer while `current` is saved: the standard choices, and `current` in size
 * order when it is none of them (a size set before these choices, or by a backup), so it shows.
 */
export function cacheSizeChoices(current: number): number[] {
  if (CACHE_SIZE_CHOICES.includes(current)) return [...CACHE_SIZE_CHOICES];
  return [...CACHE_SIZE_CHOICES, current].sort((left, right) => left - right);
}

export function toDraft(settings: ContentResourceSettings): ContentSettingsDraft {
  return {
    enabled: settings.enabled,
    paused: settings.paused,
    maxDiskBytes: settings.maxDiskBytes,
    maxContentCount: settings.maxContentCount,
    maxServeConcurrency: settings.maxServeConcurrency,
    maxUploadMiBPerSecond: settings.maxUploadBytesPerSecond / 1_048_576,
    networkCondition: settings.networkCondition,
    batteryCondition: settings.batteryCondition,
  };
}

export function toInput(
  expectedRevision: number,
  draft: ContentSettingsDraft,
  binding: NativeSessionBinding,
): ContentResourcePolicyInput {
  return {
    binding,
    expectedRevision,
    enabled: draft.enabled,
    paused: draft.paused,
    maxDiskBytes: draft.maxDiskBytes,
    maxContentCount: Math.round(draft.maxContentCount),
    maxServeConcurrency: Math.round(draft.maxServeConcurrency),
    maxUploadBytesPerSecond: Math.round(
      draft.maxUploadMiBPerSecond * 1_048_576,
    ),
    networkCondition: draft.networkCondition,
    batteryCondition: draft.batteryCondition,
  };
}

/** Whether `draft` would save anything other than `settings` hold, compared as they would save. */
export function contentDraftDirty(
  settings: ContentResourceSettings,
  draft: ContentSettingsDraft,
): boolean {
  const saved = toInput(settings.policyRevision, toDraft(settings), settings.binding);
  const next = toInput(settings.policyRevision, draft, settings.binding);
  return (Object.keys(saved) as (keyof ContentResourcePolicyInput)[]).some(
    (key) => saved[key] !== next[key],
  );
}

export function numberValue(raw: string, min: number, max: number): number {
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return min;
  return Math.min(max, Math.max(min, parsed));
}
