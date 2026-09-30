import { describe, expect, it } from "vitest";

import type { ContentResourceSettings } from "../../bridge/backend";
import { numberValue, releasesCopies, toDraft, toInput } from "./contentPolicyModel";

describe("content policy model", () => {
  it("round trips every editable field with exact expected revision", () => {
    const settings = fixture();
    expect(toInput(settings.policyRevision, toDraft(settings))).toEqual({
      expectedRevision: 17,
      enabled: true,
      paused: false,
      maxDiskBytes: 2_147_483_648,
      maxContentCount: 120,
      maxServeConcurrency: 4,
      maxUploadBytesPerSecond: 3_145_728,
      networkCondition: "allow_unknown",
      batteryCondition: "require_allowed",
      retentionMs: 259_200_000,
    });
  });

  it("bounds numeric draft input", () => {
    expect(numberValue("bad", 1, 5)).toBe(1);
    expect(numberValue("-2", 1, 5)).toBe(1);
    expect(numberValue("8", 1, 5)).toBe(5);
    expect(numberValue("3.5", 1, 5)).toBe(3.5);
  });
});

describe("releasesCopies: what saving lets go of", () => {
  // The device keeps 10 copies of others' files, 1 MB together, under a 2 GiB, 120 copy, 3 day policy.
  const kept: ContentResourceSettings = { ...fixture(), ciphertextBytes: 1_000_000, contentCount: 10 };
  const saving = (change: Partial<ReturnType<typeof toDraft>>) =>
    releasesCopies(kept, { ...toDraft(kept), ...change });

  it("lets go of nothing when the policy is saved as it is", () => {
    expect(releasesCopies(kept, toDraft(kept))).toBe(false);
  });

  it("lets go of nothing for a change to what does not keep copies", () => {
    expect(
      saving({ paused: true, enabled: false, maxServeConcurrency: 0, maxUploadMiBPerSecond: 0 }),
    ).toBe(false);
    expect(
      saving({ networkCondition: "allow_constrained", batteryCondition: "allow_constrained" }),
    ).toBe(false);
  });

  it("lets go when the disk limit falls below what is kept, and 0 keeps none", () => {
    expect(saving({ maxDiskGiB: 1_000_000 / 1_073_741_824 })).toBe(false);
    expect(saving({ maxDiskGiB: 500_000 / 1_073_741_824 })).toBe(true);
    expect(saving({ maxDiskGiB: 0 })).toBe(true);
  });

  it("lets go when the content limit falls below the copies kept, and 0 keeps none", () => {
    expect(saving({ maxContentCount: 10 })).toBe(false);
    expect(saving({ maxContentCount: 9 })).toBe(true);
    expect(saving({ maxContentCount: 0 })).toBe(true);
  });

  it("lets go when a retention is shorter, or new, and not when it is longer or removed", () => {
    expect(saving({ retentionDays: 2 })).toBe(true);
    expect(saving({ retentionDays: 3 })).toBe(false);
    expect(saving({ retentionDays: 30 })).toBe(false);
    expect(saving({ retentionDays: 0 })).toBe(false);
    const unlimited: ContentResourceSettings = { ...kept, retentionMs: 0 };
    expect(releasesCopies(unlimited, { ...toDraft(unlimited), retentionDays: 30 })).toBe(true);
  });

  it("lets go of nothing when nothing is kept", () => {
    const empty: ContentResourceSettings = { ...kept, ciphertextBytes: 0, contentCount: 0 };
    const stricter = { ...toDraft(empty), maxDiskGiB: 0, maxContentCount: 0, retentionDays: 1 };
    expect(releasesCopies(empty, stricter)).toBe(false);
  });

  it("counts only the copies of others' files, not the user's own uploads", () => {
    const own: ContentResourceSettings = {
      ...kept,
      ownCiphertextBytes: 9_000_000_000,
      ownContentCount: 500,
    };
    expect(releasesCopies(own, toDraft(own))).toBe(false);
  });
});

function fixture(): ContentResourceSettings {
  return {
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
    retentionMs: 259_200_000,
    networkSignal: "allowed",
    batterySignal: "unknown",
    ciphertextBytes: 512,
    contentCount: 2,
    ownCiphertextBytes: 256,
    ownContentCount: 1,
    decision: "allowed",
  };
}
