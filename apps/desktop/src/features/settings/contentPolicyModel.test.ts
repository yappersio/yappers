import { describe, expect, it } from "vitest";

import type { ContentResourceSettings } from "../../bridge/backend";
import {
  CACHE_SIZE_CHOICES,
  UNLIMITED_CACHE_BYTES,
  cacheSizeChoices,
  customCacheMaximum,
  contentDraftDirty,
  toDraft,
  toInput,
} from "./contentPolicyModel";

describe("content policy model", () => {
  it("round trips every editable field with exact expected revision", () => {
    const settings = fixture();
    expect(toInput(settings.policyRevision, toDraft(settings), settings.binding)).toEqual({
      binding: settings.binding,
      expectedRevision: 17,
      enabled: true,
      paused: false,
      maxDiskBytes: 2_147_483_648,
      maxContentCount: 120,
      maxServeConcurrency: 4,
      maxUploadBytesPerSecond: 3_145_728,
      networkCondition: "allow_unknown",
      batteryCondition: "require_allowed",
    });
  });

  it("is dirty only for a draft that would save another value", () => {
    const settings = fixture();
    const draft = toDraft(settings);
    expect(contentDraftDirty(settings, draft)).toBe(false);
    expect(contentDraftDirty(settings, { ...draft, paused: true })).toBe(true);
    expect(contentDraftDirty(settings, { ...draft, maxDiskBytes: UNLIMITED_CACHE_BYTES })).toBe(
      true,
    );
    expect(contentDraftDirty(settings, { ...draft, networkCondition: "require_allowed" })).toBe(
      true,
    );
  });

  it("counts existing copies toward disk capacity and reserves Unlimited", () => {
    expect(customCacheMaximum(1048576, 1048576)).toBe(2097152);
    expect(customCacheMaximum(Number.MAX_SAFE_INTEGER, 800)).toBe(UNLIMITED_CACHE_BYTES - 1);
  });

  it("offers the standard cache sizes, and a saved custom size in size order", () => {
    expect(cacheSizeChoices(2_147_483_648)).toEqual(CACHE_SIZE_CHOICES);
    expect(cacheSizeChoices(UNLIMITED_CACHE_BYTES)).toEqual(CACHE_SIZE_CHOICES);
    expect(cacheSizeChoices(3 * 1_073_741_824)).toEqual([
      0,
      1_073_741_824,
      2_147_483_648,
      3 * 1_073_741_824,
      5 * 1_073_741_824,
      10 * 1_073_741_824,
      UNLIMITED_CACHE_BYTES,
    ]);
    expect(UNLIMITED_CACHE_BYTES).toBe(2 ** 53 - 1);
  });

});

function fixture(): ContentResourceSettings {
  return {
    binding: { accountId: 'a'.repeat(64), localDeviceId: 'b'.repeat(64), localDeviceGeneration: 1, sessionId: '1', networkGeneration: '1' },
    revision: 20,
    policyRevision: 17,
    enabled: true,
    paused: false,
    maxDiskBytes: 2_147_483_648,
    maxContentCount: 120,
    maxServeConcurrency: 4,
    maxUploadBytesPerSecond: 3_145_728,
    networkCondition: "allow_unknown",
    batteryCondition: "require_allowed",
    networkSignal: "allowed",
    batterySignal: "unknown",
    freeDiskBytes: 4_294_967_296,
    ciphertextBytes: 512,
    contentCount: 2,
    ownCiphertextBytes: 256,
    ownContentCount: 1,
    receivedCiphertextBytes: 512,
    receivedContentCount: 2,
    decision: "allowed",
  };
}
