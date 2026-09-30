import type {
  ContentConditionPolicy,
  ContentResourcePolicyInput,
  ContentResourceSettings,
} from "../../bridge/backend";

export interface ContentSettingsDraft {
  enabled: boolean;
  paused: boolean;
  maxDiskGiB: number;
  maxContentCount: number;
  maxServeConcurrency: number;
  maxUploadMiBPerSecond: number;
  networkCondition: ContentConditionPolicy;
  batteryCondition: ContentConditionPolicy;
  retentionDays: number;
}

export function toDraft(settings: ContentResourceSettings): ContentSettingsDraft {
  return {
    enabled: settings.enabled,
    paused: settings.paused,
    maxDiskGiB: settings.maxDiskBytes / 1_073_741_824,
    maxContentCount: settings.maxContentCount,
    maxServeConcurrency: settings.maxServeConcurrency,
    maxUploadMiBPerSecond: settings.maxUploadBytesPerSecond / 1_048_576,
    networkCondition: settings.networkCondition,
    batteryCondition: settings.batteryCondition,
    retentionDays: settings.retentionMs / 86_400_000,
  };
}

export function toInput(
  expectedRevision: number,
  draft: ContentSettingsDraft,
): ContentResourcePolicyInput {
  return {
    expectedRevision,
    enabled: draft.enabled,
    paused: draft.paused,
    maxDiskBytes: Math.round(draft.maxDiskGiB * 1_073_741_824),
    maxContentCount: Math.round(draft.maxContentCount),
    maxServeConcurrency: Math.round(draft.maxServeConcurrency),
    maxUploadBytesPerSecond: Math.round(
      draft.maxUploadMiBPerSecond * 1_048_576,
    ),
    networkCondition: draft.networkCondition,
    batteryCondition: draft.batteryCondition,
    retentionMs: Math.round(draft.retentionDays * 86_400_000),
  };
}

/**
 * Whether saving `draft` lets go of copies of other people's files that `settings` keeps now
 * (`enforce_content_custody`, which runs as the settings are saved): the disk or the content limit
 * is under what is kept (0 keeps none), or a retention is new or shorter, which releases the
 * copies unused for that long. Nothing kept, nothing to release.
 */
export function releasesCopies(
  settings: ContentResourceSettings,
  draft: ContentSettingsDraft,
): boolean {
  if (settings.contentCount === 0) return false;
  const input = toInput(settings.policyRevision, draft);
  if (input.maxDiskBytes < settings.ciphertextBytes) return true;
  if (input.maxContentCount < settings.contentCount) return true;
  return (
    input.retentionMs > 0 &&
    (settings.retentionMs === 0 || input.retentionMs < settings.retentionMs)
  );
}

export function numberValue(raw: string, min: number, max: number): number {
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return min;
  return Math.min(max, Math.max(min, parsed));
}
