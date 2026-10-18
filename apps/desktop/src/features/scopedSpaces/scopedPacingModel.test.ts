import { describe, expect, it } from "vitest";

import {
  composerPacingAfterSend,
  composerPacingOf,
  composerWait,
  scopedPruneCutoffMs,
  waitParts,
} from "./scopedPacingModel";

const PACING = {
  slowModeSeconds: 0,
  newMemberWaitMinutes: 0,
  exempt: false,
  wait: null,
  newcomerUntilMs: null,
};

describe("composerWait", () => {
  it("waits out the rate limit once five messages went within five seconds", () => {
    let pacing = composerPacingOf(PACING);
    for (const at of [1_000, 1_100, 1_200, 1_300]) pacing = composerPacingAfterSend(pacing, at);
    expect(composerWait(pacing, 1_400)).toBeNull();
    pacing = composerPacingAfterSend(pacing, 1_400);
    expect(composerWait(pacing, 1_500)).toEqual({ pace: "tooFast", untilMs: 6_000 });
    expect(composerWait(pacing, 6_000)).toBeNull();
  });

  it("waits out slow mode after each message, and the latest of several waits", () => {
    let pacing = composerPacingOf({ ...PACING, slowModeSeconds: 30 });
    expect(composerWait(pacing, 0)).toBeNull();
    pacing = composerPacingAfterSend(pacing, 10_000);
    expect(composerWait(pacing, 10_001)).toEqual({ pace: "slowMode", untilMs: 40_000 });
    const reported = composerPacingOf({
      ...PACING,
      slowModeSeconds: 30,
      wait: { pace: "newMemberWait", untilMs: 90_000 },
    });
    expect(composerWait(composerPacingAfterSend(reported, 10_000), 20_000)).toEqual({
      pace: "newMemberWait",
      untilMs: 90_000,
    });
  });

  it("lets an exempt reader send at once", () => {
    let pacing = composerPacingOf({ ...PACING, slowModeSeconds: 30, exempt: true });
    for (const at of [1, 2, 3, 4, 5, 6]) pacing = composerPacingAfterSend(pacing, at);
    expect(composerWait(pacing, 7)).toBeNull();
  });
});

describe("waitParts and scopedPruneCutoffMs", () => {
  it("rounds a wait up to whole seconds", () => {
    expect(waitParts(61_001)).toEqual({ minutes: 1, seconds: 2 });
    expect(waitParts(999)).toEqual({ minutes: 0, seconds: 1 });
    expect(waitParts(-5)).toEqual({ minutes: 0, seconds: 0 });
  });

  it("names a cutoff that many days back, never zero", () => {
    expect(scopedPruneCutoffMs("month", 31 * 86_400_000)).toBe(86_400_000);
    expect(scopedPruneCutoffMs("year", 0)).toBe(1);
  });
});
