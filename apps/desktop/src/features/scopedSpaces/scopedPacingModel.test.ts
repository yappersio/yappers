import { describe, expect, it } from "vitest";

import type { ScopedSendPace } from "../../bridge/scopedModerationBridge";
import {
  composerPacingAfterSend,
  composerPacingOf,
  composerWait,
  scopedPruneCutoffMs,
  waitParts,
  carriesLink,
  mentionCount,
  newcomerBlock,
  newcomerLeftMs,
  newcomerLeftParts,
  composerPaceLine,
  paceLocksComposer,
  type ComposerPaceText,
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

describe("the newcomer limits (#56)", () => {
  it("reads links and mentions as the backend does", () => {
    expect(carriesLink("see HTTPS://example.org")).toBe(true);
    expect(carriesLink("www.example.org")).toBe(true);
    expect(carriesLink("example dot org")).toBe(false);
    expect(mentionCount("@ada @Bob and @cem")).toBe(3);
    expect(mentionCount("@ada @bob @cem @dan")).toBe(4);
    expect(mentionCount("mail@caner.test @ 2 x.@y")).toBe(0);
    expect(newcomerBlock("hi @a @b @c")).toBeNull();
    expect(newcomerBlock("hi @a @b @c @d")).toBe("mentions");
    expect(newcomerBlock("@a @b @c @d https://x.org")).toBe("link");
  });

  it("runs only while the reader is on them and not exempt", () => {
    const on = composerPacingOf({ ...PACING, newcomerUntilMs: 10_000 });
    expect(newcomerLeftMs(on, 4_000)).toBe(6_000);
    expect(newcomerLeftMs(on, 10_000)).toBeNull();
    expect(newcomerLeftMs(composerPacingOf({ ...PACING, exempt: true, newcomerUntilMs: 10_000 }), 0)).toBeNull();
    expect(newcomerLeftMs(composerPacingOf(PACING), 0)).toBeNull();
    expect(newcomerLeftMs(null, 0)).toBeNull();
  });

  it("says hours from an hour on, rounded up, else minutes", () => {
    expect(newcomerLeftParts(17.2 * 3_600_000)).toEqual({ unit: "hour", value: 18 });
    expect(newcomerLeftParts(59 * 60_000 + 1)).toEqual({ unit: "hour", value: 1 });
    expect(newcomerLeftParts(45 * 60_000)).toEqual({ unit: "minute", value: 45 });
    expect(newcomerLeftParts(10)).toEqual({ unit: "minute", value: 1 });
  });
});

describe("the composer's wait line", () => {
  const text: ComposerPaceText = {
    waitTime: (minutes, seconds) => `${minutes}:${seconds}`,
    composerTooFast: (wait) => `fast ${wait}`,
    composerSlowModeWait: (wait) => `slow ${wait}`,
    composerNewMemberWait: (wait) => `new ${wait}`,
    composerTimedOut: (until) => `timeout until ${until}`,
    composerOnboardingPending: "finish onboarding",
  };

  it("counts down every wait but a timeout, which says when it ends", () => {
    const now = Date.UTC(2026, 10, 27, 10, 0, 0);
    const wait = (pace: ScopedSendPace, leftMs: number) => ({
      pace, leftMs, untilMs: now + leftMs,
    });
    expect(composerPaceLine(wait("tooFast", 3_000), "en", text)).toBe("fast 0:3");
    expect(composerPaceLine(wait("slowMode", 65_000), "en", text)).toBe("slow 1:5");
    expect(composerPaceLine(wait("newMemberWait", 1_000), "en", text)).toBe("new 0:1");
    const timedOut = composerPaceLine(wait("timedOut", 3_600_000), "en", text);
    expect(timedOut.startsWith("timeout until ")).toBe(true);
    expect(timedOut.length).toBeGreaterThan("timeout until ".length);
    expect(composerPaceLine(wait("onboardingPending", Number.MAX_SAFE_INTEGER), "en", text)).toBe("finish onboarding");
  });

  it("locks the text box for a new member's wait and a timeout only", () => {
    expect(paceLocksComposer("timedOut")).toBe(true);
    expect(paceLocksComposer("newMemberWait")).toBe(true);
    expect(paceLocksComposer("onboardingPending")).toBe(true);
    expect(paceLocksComposer("slowMode")).toBe(false);
    expect(paceLocksComposer("tooFast")).toBe(false);
  });
});
