import type {
  ContentConditionPolicy,
  ContentResourcePolicyInput,
  ContentResourceSettings,
} from "../../bridge/backend";
import type { NativeSessionBinding } from "../../bridge/sessionBinding";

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
  binding: NativeSessionBinding,
): ContentResourcePolicyInput {
  return {
    binding,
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
