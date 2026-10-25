import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  clearOnboardingProgress,
  NO_ONBOARDING_PROGRESS,
  readOnboardingProgress,
  RESUME_WINDOW_MS,
  saveOnboardingProgress,
} from "./onboardingProgress";

const AT = 1_800_000_000_000;
const KEY = "yappers.onboarding.progress.v1";
const PERMISSIONS_STEP = { experience: true, privacy: true, mode: "lite" as const, permissions: false };

describe("onboarding progress", () => {
  const stored = new Map<string, string>();
  beforeEach(() => {
    stored.clear();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => stored.get(key) ?? null,
      setItem: (key: string, value: string) => void stored.set(key, value),
      removeItem: (key: string) => void stored.delete(key),
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("resumes a setup restarted within the window where it was", () => {
    saveOnboardingProgress(PERMISSIONS_STEP, AT);
    expect(readOnboardingProgress(AT + 60_000)).toEqual(PERMISSIONS_STEP);
    expect(readOnboardingProgress(AT + RESUME_WINDOW_MS)).toEqual(PERMISSIONS_STEP);
  });

  it("starts over after the window, from a record of the future, or once cleared", () => {
    saveOnboardingProgress(PERMISSIONS_STEP, AT);
    expect(readOnboardingProgress(AT + RESUME_WINDOW_MS + 1)).toEqual(NO_ONBOARDING_PROGRESS);
    expect(readOnboardingProgress(AT - 1)).toEqual(NO_ONBOARDING_PROGRESS);
    clearOnboardingProgress();
    expect(readOnboardingProgress(AT)).toEqual(NO_ONBOARDING_PROGRESS);
  });

  it("starts over from a record it cannot read", () => {
    for (const raw of ["{", "null", JSON.stringify({ ...PERMISSIONS_STEP, mode: "rooms", savedAtMs: AT }), JSON.stringify({ ...PERMISSIONS_STEP, savedAtMs: "now" })]) {
      stored.set(KEY, raw);
      expect(readOnboardingProgress(AT)).toEqual(NO_ONBOARDING_PROGRESS);
    }
  });
});
