import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../../test/scopedStorage";

const AT = 1_800_000_000_000;
const SLOT = "0123456789abcdef";
const KEY = `a.${SLOT}.yappers.onboarding.progress.v1`;
const PERMISSIONS_STEP = { experience: true, privacy: true, mode: "lite" as const, permissions: false };

describe("onboarding progress", () => {
  let stored: Storage;
  let progress: typeof import("./onboardingProgress");
  beforeEach(async () => {
    stored = useSlot(SLOT);
    vi.resetModules();
    progress = await import("./onboardingProgress");
  });
  afterEach(() => vi.unstubAllGlobals());

  it("resumes a setup restarted within the window where it was", () => {
    const { readOnboardingProgress, RESUME_WINDOW_MS, saveOnboardingProgress } = progress;
    saveOnboardingProgress(PERMISSIONS_STEP, AT);
    expect(readOnboardingProgress(AT + 60_000)).toEqual(PERMISSIONS_STEP);
    expect(readOnboardingProgress(AT + RESUME_WINDOW_MS)).toEqual(PERMISSIONS_STEP);
  });

  it("starts over after the window, from a record of the future, or once cleared", () => {
    const { clearOnboardingProgress, NO_ONBOARDING_PROGRESS, readOnboardingProgress, RESUME_WINDOW_MS, saveOnboardingProgress } = progress;
    saveOnboardingProgress(PERMISSIONS_STEP, AT);
    expect(readOnboardingProgress(AT + RESUME_WINDOW_MS + 1)).toEqual(NO_ONBOARDING_PROGRESS);
    expect(readOnboardingProgress(AT - 1)).toEqual(NO_ONBOARDING_PROGRESS);
    clearOnboardingProgress();
    expect(readOnboardingProgress(AT)).toEqual(NO_ONBOARDING_PROGRESS);
  });

  it("starts over from a record it cannot read", () => {
    const { NO_ONBOARDING_PROGRESS, readOnboardingProgress } = progress;
    for (const raw of ["{", "null", JSON.stringify({ ...PERMISSIONS_STEP, mode: "rooms", savedAtMs: AT }), JSON.stringify({ ...PERMISSIONS_STEP, savedAtMs: "now" })]) {
      stored.setItem(KEY, raw);
      expect(readOnboardingProgress(AT)).toEqual(NO_ONBOARDING_PROGRESS);
    }
  });
});
